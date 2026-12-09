//! Where a connection comes from.
//!
//! A relay that takes its connections itself knows each one's address from the
//! socket. One behind a proxy sees only the proxy there, so the proxy writes
//! the client's address first on every connection, as a PROXY protocol
//! version 2 header. The relay reads that header only when it is told it stands
//! behind such a proxy. Anyone who reaches a relay directly could write one,
//! and name any address.

use crate::deadline::ReadUntil;
use std::io::{self, ErrorKind, Read};
use std::net::{IpAddr, Ipv6Addr, TcpStream};
use std::time::Instant;

/// Where the relay learns a connection's address.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sources {
    /// The address of the socket. For a relay that takes connections itself.
    #[default]
    Peer,
    /// The PROXY protocol version 2 header that the proxy in front writes first
    /// on every connection. A connection without one is closed.
    ProxyHeader,
}

/// Where a dial comes from, as the relay counts it: an IPv4 address, or the
/// `/56` an IPv6 address is in.
///
/// A home, an office or a rented server gets a `/56` or a `/64` of IPv6
/// addresses and may dial from any of them. Counted by address, it would never
/// run out of dials.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Source(IpAddr);

const IPV6_PREFIX: u32 = 56;

impl Source {
    pub(crate) fn of(address: IpAddr) -> Self {
        match address.to_canonical() {
            IpAddr::V6(address) => {
                let prefix = u128::from(address) & !(u128::MAX >> IPV6_PREFIX);
                Self(IpAddr::V6(Ipv6Addr::from(prefix)))
            }
            address => Self(address),
        }
    }
}

impl Sources {
    /// Where `stream` comes from. With [`Self::ProxyHeader`] this reads the
    /// header by `deadline`, and the connection's own first byte is next.
    pub(crate) fn read(self, stream: &TcpStream, deadline: Instant) -> io::Result<Source> {
        let named = match self {
            Self::Peer => None,
            Self::ProxyHeader => read_proxy_header(&mut ReadUntil { stream, deadline })?,
        };
        let address = match named {
            Some(address) => address,
            None => stream.peer_addr()?.ip(),
        };
        Ok(Source::of(address))
    }
}

/// The PROXY protocol version 2 signature.
const SIGNATURE: [u8; 12] = *b"\r\n\r\n\0\r\nQUIT\n";

/// The client's address from a PROXY protocol version 2 header, read to its
/// end. `None` when the header names no client: a connection the proxy made for
/// itself (`LOCAL`), or an address family other than IPv4 and IPv6.
fn read_proxy_header(reader: &mut impl Read) -> io::Result<Option<IpAddr>> {
    let signature = read_array::<12>(reader)?;
    let [version_command, family, length @ ..] = read_array::<4>(reader)?;
    if signature != SIGNATURE || version_command >> 4 != 2 {
        return Err(invalid("not a PROXY protocol version 2 header"));
    }
    // What follows the fixed part: the addresses and ports, then anything the
    // proxy adds, which this relay skips.
    let mut rest = reader.take(u64::from(u16::from_be_bytes(length)));
    let address = match (version_command & 0x0F, family >> 4) {
        (LOCAL, _) => None,
        (PROXY, INET) => Some(IpAddr::from(read_array::<4>(&mut rest)?)),
        (PROXY, INET6) => Some(IpAddr::from(read_array::<16>(&mut rest)?)),
        (PROXY, _) => None,
        _ => return Err(invalid("a PROXY protocol command this relay doesn't know")),
    };
    io::copy(&mut rest, &mut io::sink())?;
    if rest.limit() > 0 {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    Ok(address)
}

const LOCAL: u8 = 0x0;
const PROXY: u8 = 0x1;
const INET: u8 = 0x1;
const INET6: u8 = 0x2;

fn read_array<const N: usize>(reader: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn invalid(what: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, what)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::net::{Ipv4Addr, TcpListener};
    use std::time::Duration;

    /// A header as a proxy sends it: the signature, then version 2 and
    /// `command`, `family`, the length of what follows and that.
    fn header(command: u8, family: u8, rest: &[u8]) -> Vec<u8> {
        let length = u16::try_from(rest.len()).expect("fits");
        let mut header = SIGNATURE.to_vec();
        header.extend([0x20 | command, family]);
        header.extend(length.to_be_bytes());
        header.extend(rest);
        header
    }

    /// A client at 192.0.2.7:51000 that dialled 198.51.100.1:8787.
    const TCP4: [u8; 12] = [192, 0, 2, 7, 198, 51, 100, 1, 0xC7, 0x38, 0x22, 0x53];

    fn read(bytes: &[u8]) -> io::Result<Option<IpAddr>> {
        read_proxy_header(&mut &bytes[..])
    }

    #[test]
    fn an_ipv4_client_is_named_and_the_connection_goes_on_after_the_header() {
        let mut bytes = header(PROXY, 0x11, &TCP4);
        bytes.extend(b"hello");
        let mut reader = &bytes[..];

        let address = read_proxy_header(&mut reader).expect("a header");

        assert_eq!(address, Some(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 7))));
        assert_eq!(reader, b"hello");
    }

    #[test]
    fn an_ipv6_client_is_named() {
        let client: Ipv6Addr = "2001:db8:1:2::7".parse().expect("an address");
        let mut rest = client.octets().to_vec();
        rest.extend([0u8; 16 + 4]);

        let address = read(&header(PROXY, 0x21, &rest)).expect("a header");

        assert_eq!(address, Some(IpAddr::V6(client)));
    }

    #[test]
    fn what_the_proxy_adds_after_the_addresses_is_skipped() {
        let mut rest = TCP4.to_vec();
        // A type-length-value the relay has no use for.
        rest.extend([0x04, 0x00, 0x03, b'a', b'b', b'c']);
        let mut bytes = header(PROXY, 0x11, &rest);
        bytes.extend(b"hello");
        let mut reader = &bytes[..];

        read_proxy_header(&mut reader).expect("a header");

        assert_eq!(reader, b"hello");
    }

    #[test]
    fn a_header_that_names_no_client_leaves_the_address_to_the_socket() {
        assert_eq!(read(&header(LOCAL, 0x00, &[])).expect("local"), None);
        assert_eq!(read(&header(PROXY, 0x00, &[])).expect("unspecified"), None);
        assert_eq!(read(&header(PROXY, 0x31, &[0; 216])).expect("unix"), None);
    }

    #[test]
    fn anything_else_closes_the_connection() {
        let hello = b"\x00\x00\x00\x40{\"relay_protocol_version\":1}";
        let mut version_one = header(PROXY, 0x11, &TCP4);
        version_one[12] = 0x11;
        let unknown_command = header(0x2, 0x11, &TCP4);
        let short = header(PROXY, 0x11, &TCP4[..3]);
        let mut cut = header(PROXY, 0x11, &TCP4);
        cut.truncate(cut.len() - 1);

        for bytes in [
            &hello[..],
            b"PROXY TCP4 192.0.2.7 198.51.100.1 51000 8787\r\n",
            &version_one,
            &unknown_command,
            &short,
            &cut,
        ] {
            assert!(read(bytes).is_err(), "{bytes:?}");
        }
    }

    #[test]
    fn a_source_is_an_ipv4_address_or_an_ipv6_slash_56() {
        let source = |address: &str| Source::of(address.parse().expect("an address"));

        assert_eq!(source("192.0.2.7"), source("::ffff:192.0.2.7"));
        assert_ne!(source("192.0.2.7"), source("192.0.2.8"));
        assert_eq!(source("2001:db8:0:ab::1"), source("2001:db8:0:ff:1:2:3:4"));
        assert_ne!(source("2001:db8:0:ab::1"), source("2001:db8:0:1ab::1"));
    }

    /// The relay's end of a connection on which `sent` was written, and the
    /// other end, which stays open while it is held.
    fn connection_that_sent(sent: &[u8]) -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("binds");
        let mut client =
            TcpStream::connect(listener.local_addr().expect("address")).expect("dials");
        client.write_all(sent).expect("writes");
        (listener.accept().expect("accepts").0, client)
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    #[test]
    fn the_socket_or_the_proxys_header_says_where_a_connection_comes_from() {
        let mut sent = header(PROXY, 0x11, &TCP4);
        sent.extend(b"hello");

        let peer = Sources::Peer.read(&connection_that_sent(&sent).0, soon());
        let (proxied, _client) = connection_that_sent(&sent);
        let named = Sources::ProxyHeader.read(&proxied, soon());

        assert_eq!(
            peer.expect("the socket"),
            Source::of(Ipv4Addr::LOCALHOST.into())
        );
        assert_eq!(
            named.expect("the header"),
            Source::of(Ipv4Addr::new(192, 0, 2, 7).into())
        );
        let mut next = [0u8; 5];
        (&proxied)
            .read_exact(&mut next)
            .expect("the connection's own bytes");
        assert_eq!(&next, b"hello");
    }

    #[test]
    fn a_proxy_that_never_finishes_its_header_runs_into_the_deadline() {
        let (silent, _client) = connection_that_sent(&SIGNATURE);

        let read = Sources::ProxyHeader.read(&silent, Instant::now() + Duration::from_millis(50));

        assert!(read.is_err());
    }
}
