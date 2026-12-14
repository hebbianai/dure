//! Which networks this device is on, as a value two censuses can compare.
//!
//! A server the census could not reach is not dialed again for a while
//! ([`crate::census::CensusMemory`]), unless the device moved: joined Wi-Fi,
//! fell back to cellular, or turned a VPN on. Each of those adds, drops or
//! renumbers an interface, so the up interfaces' names and addresses are the
//! signal, read from the OS on demand rather than watched.

/// Every up, non-loopback interface with its address, sorted. Link-local IPv6
/// addresses are left out: they say nothing about what the device can route
/// to, and some interfaces renumber them on their own. Empty when the OS
/// cannot list them; that reads as one more move, which only means dialing
/// again.
#[cfg(unix)]
pub fn current() -> Vec<String> {
    use nix::ifaddrs::getifaddrs;
    use nix::net::if_::InterfaceFlags;
    use std::net::IpAddr;

    let Ok(addresses) = getifaddrs() else {
        return Vec::new();
    };
    let mut networks: Vec<String> = addresses
        .filter(|entry| {
            entry.flags.contains(InterfaceFlags::IFF_UP)
                && !entry.flags.contains(InterfaceFlags::IFF_LOOPBACK)
        })
        .filter_map(|entry| {
            let address = entry.address?;
            let ip = match (address.as_sockaddr_in(), address.as_sockaddr_in6()) {
                (Some(v4), _) => IpAddr::V4(v4.ip()),
                (_, Some(v6)) if !v6.ip().is_unicast_link_local() => IpAddr::V6(v6.ip()),
                _ => return None,
            };
            Some(format!("{} {ip}", entry.interface_name))
        })
        .collect();
    networks.sort();
    networks.dedup();
    networks
}

#[cfg(not(unix))]
pub fn current() -> Vec<String> {
    Vec::new()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Read twice with nothing moving in between, the answer is the same, so a
    /// census never forgets its misses for no reason.
    #[test]
    fn the_same_networks_read_the_same_twice() {
        assert_eq!(current(), current());
    }
}
