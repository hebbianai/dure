//! The backend's host for Claude's account usage reader
//! (`dure_provider_profile::usage_check::claude_reader`): its HTTPS client,
//! the login it reads from each account's credential file, the programs it
//! sees running, and `claude` as the backend's own launches find it.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use dure_provider_profile::claude_login::CLAUDE_CREDENTIAL_FILE;
use dure_provider_profile::usage_check::claude::{
    Unreachable, UsageHttp, UsageHttpAnswer, UsageHttpBody,
};
use dure_provider_profile::usage_check::claude_reader::{
    self, ClaudeUsageHost, LoginShellCommand, LoginShellError, LoginStoreError, REQUEST_TIMEOUT,
    RunningProgram,
};
use dure_provider_profile::usage_check::{
    StoredLoginStamp, StoredLoginUnreadable, credential_file_stamp, read_credential_file,
};
use ureq::config::AutoHeaderValue;
use ureq::http::HeaderValue;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::provider_executable::{
    provider_environment, provider_executable_missing, resolve_provider_executable,
};

/// Claude's usage reader as the backend runs it.
pub(crate) type ClaudeUsage = claude_reader::ClaudeUsage<BackendClaude>;

/// What the backend gives Claude's usage reader.
pub(crate) struct BackendClaude;

impl ClaudeUsageHost for BackendClaude {
    type Http = BackendHttp;

    fn client() -> Option<BackendHttp> {
        Some(BackendHttp::with_timeout(REQUEST_TIMEOUT))
    }

    async fn login_stamp(directory: &Path, _scoped: bool) -> Vec<StoredLoginStamp> {
        let file = directory.join(CLAUDE_CREDENTIAL_FILE);
        tokio::task::spawn_blocking(move || vec![credential_file_stamp(&file)])
            .await
            .unwrap_or_else(|_| vec![StoredLoginStamp::Unknown])
    }

    async fn stored_login(
        directory: &Path,
        _scoped: bool,
    ) -> Result<Option<Vec<u8>>, LoginStoreError> {
        let file = directory.join(CLAUDE_CREDENTIAL_FILE);
        tokio::task::spawn_blocking(move || read_credential_file(&file))
            .await
            .unwrap_or(Err(StoredLoginUnreadable))
            .map_err(|StoredLoginUnreadable| LoginStoreError::Unreadable)
    }

    async fn running_programs() -> Option<Vec<RunningProgram>> {
        tokio::task::spawn_blocking(|| hebbian_process_sampler::running_programs().ok())
            .await
            .ok()
            .flatten()
    }

    /// `claude` as the backend's launches find it, on its own PATH, with the
    /// environment they get. The renewal sets `HOME` itself.
    async fn login_shell_command(_home: &Path) -> Result<LoginShellCommand, LoginShellError> {
        let executable = tokio::task::spawn_blocking(|| resolve_provider_executable("claude"))
            .await
            .map_err(|_| LoginShellError::Failed)?
            .map_err(|error| {
                if provider_executable_missing(&error) {
                    LoginShellError::Unavailable
                } else {
                    LoginShellError::Failed
                }
            })?;
        Ok(LoginShellCommand {
            executable,
            environment: provider_environment(),
        })
    }
}

/// The backend's HTTPS client for the usage request, built as the phone
/// hub's is: its own TLS provider, the system's trust, no redirect.
pub(crate) struct BackendHttp(ureq::Agent);

impl BackendHttp {
    fn with_timeout(timeout: Duration) -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        Self(
            ureq::Agent::config_builder()
                .tls_config(tls)
                .timeout_global(Some(timeout))
                .max_redirects(0)
                // A redirect comes back as the answer, as the app's client
                // gives it: the reader reads only a 2xx body.
                .max_redirects_will_error(false)
                .http_status_as_error(false)
                .user_agent(AutoHeaderValue::Provided(Arc::new(format!(
                    "dure/{}",
                    crate::control_plane_release_version()
                ))))
                .build()
                .new_agent(),
        )
    }
}

impl UsageHttp for BackendHttp {
    async fn get<'a>(
        &'a self,
        url: &'a str,
        bearer: &'a str,
        headers: &'a [(&'a str, &'a str)],
        max_bytes: usize,
    ) -> Result<UsageHttpAnswer, Unreachable> {
        let mut authorization =
            HeaderValue::from_str(&format!("Bearer {bearer}")).map_err(|_| Unreachable)?;
        authorization.set_sensitive(true);
        let agent = self.0.clone();
        let url = url.to_owned();
        let headers = headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect::<Vec<_>>();
        tokio::task::spawn_blocking(move || {
            let mut request = agent.get(&url).header("authorization", authorization);
            for (name, value) in &headers {
                request = request.header(name, value);
            }
            let mut response = request.call().map_err(|_| Unreachable)?;
            let status = response.status().as_u16();
            if !response.status().is_success() {
                return Ok(UsageHttpAnswer {
                    status,
                    body: UsageHttpBody::Read(Vec::new()),
                });
            }
            let body = match response
                .body_mut()
                .with_config()
                .limit(max_bytes as u64)
                .read_to_vec()
            {
                Ok(body) => UsageHttpBody::Read(body),
                Err(ureq::Error::BodyExceedsLimit(_)) => UsageHttpBody::OverLimit,
                Err(_) => return Err(Unreachable),
            };
            Ok(UsageHttpAnswer { status, body })
        })
        .await
        .unwrap_or(Err(Unreachable))
    }
}

#[cfg(test)]
#[path = "claude_host_tests.rs"]
mod tests;
