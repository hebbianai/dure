//! The HTTPS client for the push service, the same in every host.
//!
//! It brings its own TLS provider, so a host needs no process-wide one, and
//! trusts what the operating system trusts.

use super::{PushHttp, SignedRequest, Unreachable};
use std::sync::Arc;
use std::time::Duration;
use ureq::config::AutoHeaderValue;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(8);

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

impl PushHttp for HttpsPush {
    fn post(&self, url: &Url, request: &SignedRequest) -> Result<u16, Unreachable> {
        let body = serde_json::to_vec(request).map_err(|_| Unreachable)?;
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .root_certs(self.roots.clone())
            .build();
        ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(self.timeout))
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent(AutoHeaderValue::None)
            .build()
            .new_agent()
            .post(url.as_str())
            .content_type("application/json")
            .send(&body)
            .map(|response| response.status().as_u16())
            .map_err(|_| Unreachable)
    }
}

#[cfg(test)]
#[path = "https_tests.rs"]
mod tests;
