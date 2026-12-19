//! Where no proxy can be started, because there is no Unix socket pair to
//! hand it. An alias is still resolved by OpenSSH's own configuration, and
//! a route through a proxy is refused rather than dialled directly. The stream
//! types have no values, so the SSH client compiles unchanged.

use super::resolve::{JumpHost, Proxy, Questions};
use super::{OpenSsh, ProxyRoute, route_error};
use crate::error::SshTransportError;
use crate::session::SshEndpoint;
use std::convert::Infallible;
use std::ffi::OsStr;
use std::fmt;
use std::io;
#[cfg(windows)]
use std::os::windows::io::{AsRawSocket, RawSocket};
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// No profile: Dure starts no hop here, so `ssh -G` reads OpenSSH's own
/// configuration.
#[derive(Debug)]
pub(super) struct Profile;

impl Profile {
    pub(super) fn write(_openssh: &OpenSsh) -> Result<Self, String> {
        Ok(Self)
    }

    pub(super) fn arguments(&self) -> Vec<&OsStr> {
        Vec::new()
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

/// What libssh2 asks of a stream here, as `AsRawFd` is on Unix.
#[cfg(windows)]
impl AsRawSocket for ProxyStream {
    fn as_raw_socket(&self) -> RawSocket {
        match *self {}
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
