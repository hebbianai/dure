//! The HTTPS client for the push service, the same in every host.
//!
//! It brings its own TLS provider, so a host needs no process-wide one, and
//! trusts what the operating system trusts.

use super::{Answer, PushHttp, SignedRequest, Unreachable};
use std::sync::Arc;
use std::time::Duration;
use ureq::config::AutoHeaderValue;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(8);

/// The most of an answer's body read: a status and a key id.
const MAX_ANSWER_BYTES: u64 = 1024;

/// What an answer's JSON body says, when it says it.
#[derive(Default, serde::Deserialize)]
struct Said {
    status: Option<String>,
    key: Option<String>,
}

pub(super) struct HttpsPush {
    roots: RootCerts,
    /// For the whole request. Nothing else ends a request to a service that
    /// accepts it and never answers, and a send holds its slot until then.
    timeout: Duration,
}

impl Default for HttpsPush {
    fn default() -> Self {
        Self {
            roots: RootCerts::PlatformVerifier,
            timeout: TIMEOUT,
        }
    }
}

/// The wait a `Retry-After` header asks for, in seconds. The push service
/// sends no other form.
fn retry_after(response: &ureq::http::Response<ureq::Body>) -> Option<Duration> {
    let seconds = response.headers().get("retry-after")?.to_str().ok()?;
    seconds.trim().parse().ok().map(Duration::from_secs)
}

/// The TLS of an HTTPS client Dure builds with ureq, the push client's and
/// the backend's usage check's: its own provider, so a host needs no
/// process-wide one, trusting `roots`.
pub fn tls_config(roots: RootCerts) -> TlsConfig {
    TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .root_certs(roots)
        .build()
}

impl PushHttp for HttpsPush {
    fn post(&self, url: &Url, request: &SignedRequest) -> Result<Answer, Unreachable> {
        let body = serde_json::to_vec(request).map_err(|_| Unreachable)?;
        ureq::Agent::config_builder()
            .tls_config(tls_config(self.roots.clone()))
            .timeout_global(Some(self.timeout))
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent(AutoHeaderValue::None)
            .build()
            .new_agent()
            .post(url.as_str())
            .content_type("application/json")
            .send(&body)
            .map(|mut response| {
                let status = response.status().as_u16();
                let retry_after = retry_after(&response);
                // A body that is not one, or too long, says nothing.
                let said: Said = response
                    .body_mut()
                    .with_config()
                    .limit(MAX_ANSWER_BYTES)
                    .read_to_vec()
                    .ok()
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                    .unwrap_or_default();
                Answer {
                    status,
                    retry_after,
                    said: said.status,
                    key: said.key,
                }
            })
            .map_err(|_| Unreachable)
    }
}

#[cfg(test)]
#[path = "https_tests.rs"]
mod tests;
