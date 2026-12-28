//! Where no proxy can be started, because there is no Unix socket pair to
//! hand it. An alias is still resolved by OpenSSH's own configuration, and
//! a route through a proxy is refused rather than dialled directly. The stream
//! types have no values, so the SSH client compiles unchanged.

use super::resolve::{JumpHost, Proxy, Questions};
use super::{OpenSsh, ProxyRoute, route_error};
use crate::error::SshTransportError;
use crate::host_key::ServerConnection;
use crate::session::SshEndpoint;
use std::convert::Infallible;
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// No hop profile here. Pass a supplied configuration straight to `ssh -G`.
#[derive(Debug)]
pub(super) struct Profile(Option<std::path::PathBuf>);

impl Profile {
    pub(super) fn write(openssh: &OpenSsh) -> Result<Self, String> {
        #[cfg(windows)]
        if openssh.leaves_out_computers_config {
            let there = openssh.user_config.is_file();
            return Ok(Self(Some(if there {
                openssh.user_config.clone()
            } else {
                "none".into()
            })));
        }
        let usual = OpenSsh::of_user();
        let config = super::explicit_config(&openssh.user_config, &usual.user_config);
        Ok(Self(config.map(ToOwned::to_owned)))
    }

    pub(super) fn arguments(&self) -> Vec<&OsStr> {
        match &self.0 {
            Some(path) => vec![OsStr::new("-F"), path.as_os_str()],
            None => Vec::new(),
        }
    }
}

/// A route through a proxy, which this platform refuses.
#[derive(Debug)]
pub(super) struct PendingProxy {
    alias: String,
    route: ProxyRoute,
}

impl PendingProxy {
    pub(super) fn new(
        proxy: Proxy,
        alias: &str,
        _endpoint: &SshEndpoint,
        _user: &str,
        _questions: Questions<'_>,
    ) -> Result<Self, String> {
        Ok(Self {
            alias: alias.to_string(),
            route: proxy.route(),
        })
    }

    /// None are taken where the route is refused.
    pub(super) fn jump_hosts(&self) -> &[JumpHost] {
        &[]
    }

    pub(super) fn refusal(&self) -> Option<SshTransportError> {
        Some(route_error(
            &self.alias,
            format!(
                "it connects through {}, which Dure cannot follow on this platform yet; \
                 register an address Dure can reach directly instead",
                self.route
            ),
        ))
    }

    pub(super) fn start(self) -> Result<ProxyStream, SshTransportError> {
        Err(self
            .refusal()
            .expect("a proxy on this platform is always refused"))
    }
}

pub enum ProxyStream {}

impl ProxyStream {
    #[must_use]
    pub fn process(&self) -> RouteProcess {
        match *self {}
    }

    pub(crate) fn into_async(self) -> io::Result<AsyncProxyStream> {
        match self {}
    }
}

/// Never made either. The field keeps that private, so a caller's code after
/// [`ProxyStream::process`] is not unreachable to the compiler.
#[derive(Clone)]
pub struct RouteProcess(Infallible);

impl RouteProcess {
    pub fn explain(&self, _failure: impl fmt::Display) -> String {
        match self.0 {}
    }

    pub(crate) fn never_reached(&self, _target: String, _waiting: bool) -> SshTransportError {
        match self.0 {}
    }

    pub(crate) fn connection(&self, _waiting: bool) -> ServerConnection {
        match self.0 {}
    }
}

pub(crate) enum AsyncProxyStream {}

impl AsyncRead for AsyncProxyStream {
    fn poll_read(
        self: Pin<&mut Self>,
        _context: &mut Context<'_>,
        _buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match *self {}
    }
}

impl AsyncWrite for AsyncProxyStream {
    fn poll_write(
        self: Pin<&mut Self>,
        _context: &mut Context<'_>,
        _bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        match *self {}
    }

    fn poll_flush(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<io::Result<()>> {
        match *self {}
    }

    fn poll_shutdown(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<io::Result<()>> {
        match *self {}
    }
}
