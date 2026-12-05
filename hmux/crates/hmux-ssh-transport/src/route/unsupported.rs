//! Where no proxy stream can be made yet, a route never opens one: these types
//! have no values, so the SSH client compiles unchanged and dials directly.

use std::fmt;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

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

#[derive(Clone)]
pub enum RouteProcess {}

impl RouteProcess {
    pub fn explain(&self, _failure: impl fmt::Display) -> String {
        match *self {}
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
