//! Every HTTP request, even to a previously used host, gets a fresh client
//! with exactly the addresses checked here. No redirect or proxy can select
//! a second destination.
use super::super::{private_builder_until, remaining, Client, Duration, Error, Instant, Url};
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};

pub(super) fn host_label(url: &Url) -> Result<String, Error> {
    let mut host = url.domain().ok_or(Error::InvalidAddress)?.to_owned();
    if let Some(port) = url.port() {
        host.push_str(&format!(":{port}"));
    }
    Ok(host)
}

pub(in crate::mail) fn parse_custom_address(raw: &str) -> Result<(Url, String), Error> {
    let raw = raw.trim();
    let url = endpoint(raw).map_err(|_| Error::InvalidAddress)?;
    if raw.len() > 512 || url.as_str().len() > 512 {
        return Err(Error::InvalidAddress);
    }
    let host = host_label(&url)?;
    Ok((url, host))
}

pub(super) fn endpoint(raw: &str) -> Result<Url, Error> {
    let authority = raw
        .get(8..)
        .and_then(|s| s.split(['/', '?', '#']).next())
        .ok_or(Error::SignIn)?;
    if raw.len() > 2048
        || raw.contains(char::is_control)
        || raw.contains('\\')
        || !raw[..8].eq_ignore_ascii_case("https://")
        || authority.is_empty()
        || authority.contains('@')
    {
        return Err(Error::SignIn);
    }
    let mut url = Url::parse(raw).map_err(|_| Error::SignIn)?;
    let domain = url.domain().ok_or(Error::SignIn)?;
    let host = domain.trim_end_matches('.');
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.port() == Some(0)
        || matches!(host, "localhost" | "internal" | "local")
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.len() > 253
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return Err(Error::SignIn);
    }
    if host != domain {
        let normalized = host.to_owned();
        url.set_host(Some(&normalized)).map_err(|_| Error::SignIn)?;
        url.domain().ok_or(Error::SignIn)?;
    }
    Ok(url)
}

pub(super) fn global(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_documentation()
                || a == 0
                || a >= 224
                || (a == 100 && (64..128).contains(&b))
                || (a == 198 && matches!(b, 18 | 19))
                || matches!((a, b, c), (192, 0, 0) | (192, 88, 99)))
        }
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                return global(v4.into());
            }
            // Only allocated global unicast space. Exclude special use,
            // documentation and transition ranges within it.
            let [a, b, ..] = ip.segments();
            (0x2000..0x4000).contains(&a)
                && !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
                && a != 0x2002
                && !(0x3fff == a && b < 0x1000)
        }
    }
}

pub(super) fn public_answers(addrs: &[SocketAddr]) -> bool {
    !addrs.is_empty() && addrs.iter().all(|addr| global(addr.ip()))
}

pub(super) fn resolve_until(url: &Url, deadline: Instant) -> Result<Vec<SocketAddr>, Error> {
    let host = url.domain().ok_or(Error::SignIn)?.to_owned();
    let port = url.port().unwrap_or(443);
    let wait = remaining(deadline)?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let resolved = (host.as_str(), port)
            .to_socket_addrs()
            .map(|iter| iter.collect::<Vec<_>>());
        let _ = tx.send(resolved);
    });
    let addrs = rx
        .recv_timeout(wait)
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::Unavailable)?;
    if !public_answers(&addrs) {
        return Err(Error::InvalidAddress);
    }
    Ok(addrs)
}

pub(super) fn resolve(url: &Url) -> Result<Vec<SocketAddr>, Error> {
    resolve_until(url, Instant::now() + Duration::from_secs(20))
}

pub(super) fn pinned_until(url: &Url, deadline: Instant) -> Result<Client, Error> {
    let host = url.domain().ok_or(Error::SignIn)?;
    let addrs = resolve_until(url, deadline)?;
    private_builder_until(deadline)?
        .retry(reqwest::retry::never())
        .resolve_to_addrs(host, &addrs)
        .build()
        .map_err(|_| Error::Unavailable)
}

pub(super) fn pinned(url: &Url) -> Result<Client, Error> {
    pinned_until(url, Instant::now() + Duration::from_secs(20))
}
