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
    use std::ffi::CStr;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `getifaddrs` writes the head of a list it allocates into `head`,
    // and `freeifaddrs` below releases it once; nothing outlives that call.
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return Vec::new();
    }
    let mut networks = Vec::new();
    let mut entry = head;
    while !entry.is_null() {
        // SAFETY: `entry` is a node of the list `getifaddrs` returned, which
        // stays allocated until `freeifaddrs`.
        let node = unsafe { &*entry };
        entry = node.ifa_next;
        let flags = node.ifa_flags as libc::c_int;
        if flags & libc::IFF_UP == 0 || flags & libc::IFF_LOOPBACK != 0 || node.ifa_addr.is_null() {
            continue;
        }
        // SAFETY: `ifa_addr` is non-null and points at a socket address.
        let ip = match unsafe { (*node.ifa_addr).sa_family } as libc::c_int {
            libc::AF_INET => {
                // SAFETY: an AF_INET address is a `sockaddr_in`.
                let v4 = unsafe { &*(node.ifa_addr as *const libc::sockaddr_in) };
                IpAddr::V4(Ipv4Addr::from(u32::from_be(v4.sin_addr.s_addr)))
            }
            libc::AF_INET6 => {
                // SAFETY: an AF_INET6 address is a `sockaddr_in6`.
                let v6 = unsafe { &*(node.ifa_addr as *const libc::sockaddr_in6) };
                let ip = Ipv6Addr::from(v6.sin6_addr.s6_addr);
                if ip.is_unicast_link_local() {
                    continue;
                }
                IpAddr::V6(ip)
            }
            _ => continue,
        };
        // SAFETY: `ifa_name` is the interface's NUL-terminated name, owned by
        // the same list.
        let name = unsafe { CStr::from_ptr(node.ifa_name) }.to_string_lossy();
        networks.push(format!("{name} {ip}"));
    }
    // SAFETY: `head` came from a successful `getifaddrs` and is freed once.
    unsafe { libc::freeifaddrs(head) };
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
