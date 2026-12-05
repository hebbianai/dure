//! The stream a libssh2 session runs over.
//!
//! A Host registered from an SSH config alias is reached the way `ssh <alias>`
//! reaches it, through `hmux_ssh_transport::SshRoute`. Everything else, and
//! every Host on Windows, where that transport is not built, gets a TCP
//! connection to its address (#1216).

use super::SshOptions;
use ssh2::Session;
use std::net::TcpStream;
use std::time::Duration;

/// What can explain a failure of the stream a session was given.
pub(super) struct Attached {
    #[cfg(unix)]
    proxy: Option<hmux_ssh_transport::RouteProcess>,
}

impl Attached {
    /// `failure`, with what the route's proxy said, when the stream is one.
    pub(super) fn explain(&self, failure: String) -> String {
        #[cfg(unix)]
        if let Some(proxy) = &self.proxy {
            return proxy.explain(failure);
        }
        failure
    }
}

/// Gives `session` its stream: the Host's route when it has one.
#[cfg(unix)]
pub(super) fn attach(session: &mut Session, opts: &SshOptions) -> Result<Attached, String> {
    use hmux_ssh_transport::{SshEndpoint, SshRoute};
    let route = SshRoute::for_config_alias(opts.ssh_config_alias.as_deref())
        .map_err(|error| error.to_string())?;
    let endpoint = SshEndpoint {
        host: opts.host.clone(),
        port: opts.port.unwrap_or(22),
    };
    let proxy = match route
        .open(&endpoint, &opts.user)
        .map_err(|error| error.to_string())?
    {
        Some(proxy) => {
            let process = proxy.process();
            session.set_tcp_stream(proxy);
            Some(process)
        }
        None => {
            session.set_tcp_stream(dial(opts)?);
            None
        }
    };
    Ok(Attached { proxy })
}

#[cfg(not(unix))]
pub(super) fn attach(session: &mut Session, opts: &SshOptions) -> Result<Attached, String> {
    session.set_tcp_stream(dial(opts)?);
    Ok(Attached {})
}

fn dial(opts: &SshOptions) -> Result<TcpStream, String> {
    use std::net::ToSocketAddrs;
    let addr = format!("{}:{}", opts.host, opts.port.unwrap_or(22));
    let address = match addr.parse() {
        Ok(address) => address,
        Err(_) => addr
            .to_socket_addrs()
            .map_err(|e| format!("resolve {addr}: {e}"))?
            .next()
            .ok_or_else(|| format!("resolve {addr}: no address"))?,
    };
    let tcp = TcpStream::connect_timeout(&address, Duration::from_secs(10))
        .map_err(|e| format!("connect {addr}: {e}"))?;
    tcp.set_nodelay(true).ok();
    Ok(tcp)
}
