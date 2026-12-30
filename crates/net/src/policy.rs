//! Which destinations are public. Every connection of a visit passes this check.

use if_addrs::{IfAddr, get_if_addrs};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// False for this computer, its networks and any address that isn't globally reachable.
pub fn is_public(address: IpAddr) -> bool {
    let address = unwrapped(address);
    is_global(address) && !is_nearby(address)
}

/// The IPv4 address in an IPv6 one that only stands for it: another way to write it, or the way to reach it through the
/// NAT64 gateway of a network without IPv4.
fn unwrapped(address: IpAddr) -> IpAddr {
    let IpAddr::V6(v6) = address else { return address };
    match v6.segments() {
        [0, 0, 0, 0, 0, 0xffff, high, low] | [0x64, 0xff9b, 0, 0, 0, 0, high, low] => {
            Ipv4Addr::from(u32::from(high) << 16 | u32::from(low)).into()
        }
        _ => address,
    }
}

/// Whether one of this computer's networks holds the address. With IPv6, devices at home have global addresses too.
fn is_nearby(address: IpAddr) -> bool {
    let holds = |network: &IfAddr| match (network, address) {
        _ if network.ip() == address => true,
        // Some tunnels report no mask. They hold only their own address.
        (IfAddr::V4(own), _) if own.netmask.is_unspecified() => false,
        (IfAddr::V6(own), _) if own.netmask.is_unspecified() => false,
        (IfAddr::V4(own), IpAddr::V4(address)) => own.ip & own.netmask == address & own.netmask,
        (IfAddr::V6(own), IpAddr::V6(address)) => own.ip & own.netmask == address & own.netmask,
        _ => false,
    };
    get_if_addrs().map_or(true, |interfaces| interfaces.iter().any(|interface| holds(&interface.addr)))
}

fn is_global(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_global_v4(address),
        IpAddr::V6(address) => is_global_v6(address),
    }
}

/// Follows IANA's registry of special-purpose addresses.
fn is_global_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !matches!(
        (a, b, c),
        (0 | 10 | 127 | 224.., ..)
            | (100, 64..=127, _)
            | (169, 254, _)
            | (172, 16..=31, _)
            | (192, 0, 0 | 2)
            | (192, 88, 99)
            | (192, 168, _)
            | (198, 18 | 19, _)
            | (198, 51, 100)
            | (203, 0, 113)
    )
}

fn is_global_v6(address: Ipv6Addr) -> bool {
    match address.segments() {
        // Protocol assignments with Teredo and benchmarking, documentation, 6to4, and documentation again.
        [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, 0..=0xfff, ..] => false,
        // Only this eighth of all addresses is handed out for public use.
        [first, ..] => first >> 13 == 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first and last address of each range that isn't public, with the public neighbours on both sides.
    #[test]
    fn ranges_end_where_the_registry_says() {
        let v4 = [
            ("", "0.0.0.0", "0.255.255.255", "1.0.0.0"),
            ("9.255.255.255", "10.0.0.0", "10.255.255.255", "11.0.0.0"),
            ("100.63.255.255", "100.64.0.0", "100.127.255.255", "100.128.0.0"),
            ("126.255.255.255", "127.0.0.0", "127.255.255.255", "128.0.0.0"),
            ("169.253.255.255", "169.254.0.0", "169.254.255.255", "169.255.0.0"),
            ("172.15.255.255", "172.16.0.0", "172.31.255.255", "172.32.0.0"),
            ("191.255.255.255", "192.0.0.0", "192.0.0.255", "192.0.1.0"),
            ("192.0.1.255", "192.0.2.0", "192.0.2.255", "192.0.3.0"),
            ("192.88.98.255", "192.88.99.0", "192.88.99.255", "192.88.100.0"),
            ("192.167.255.255", "192.168.0.0", "192.168.255.255", "192.169.0.0"),
            ("198.17.255.255", "198.18.0.0", "198.19.255.255", "198.20.0.0"),
            ("198.51.99.255", "198.51.100.0", "198.51.100.255", "198.51.101.0"),
            ("203.0.112.255", "203.0.113.0", "203.0.113.255", "203.0.114.0"),
            ("223.255.255.255", "224.0.0.0", "255.255.255.255", ""),
        ];
        let v6 = [
            // Unspecified, loopback, and addresses that only look like IPv4.
            ("", "::", "::fffe:ffff:ffff", ""),
            ("", "64:ff9b:1::", "1fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff", "2000::"),
            // Teredo and benchmarking are inside.
            ("2000:ffff::", "2001::", "2001:1ff:ffff:ffff:ffff:ffff:ffff:ffff", "2001:200::"),
            ("2001:db7:ffff::", "2001:db8::", "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff", "2001:db9::"),
            ("2001:ffff::", "2002::", "2002:ffff:ffff:ffff:ffff:ffff:ffff:ffff", "2003::"),
            ("3ffe:ffff::", "3fff::", "3fff:fff:ffff:ffff:ffff:ffff:ffff:ffff", "3fff:1000::"),
            // Private, link-local and multicast are inside.
            ("3fff:ffff::", "4000::", "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff", ""),
        ];
        let is_global = |text: &str| is_global(unwrapped(text.parse().unwrap()));
        for (before, first, last, after) in v4.into_iter().chain(v6) {
            assert!(before.is_empty() || is_global(before), "{before}");
            assert!(!is_global(first), "{first}");
            assert!(!is_global(last), "{last}");
            assert!(after.is_empty() || is_global(after), "{after}");
        }
        // The IPv4 address inside decides.
        for (public, wrapped) in [
            (true, ["::ffff:93.184.216.34", "64:ff9b::93.184.216.34"]),
            (false, ["::ffff:127.0.0.1", "64:ff9b::127.0.0.1"]),
            (false, ["::ffff:192.168.1.1", "64:ff9b::192.168.1.1"]),
        ] {
            assert_eq!(wrapped.map(is_global), [public; 2], "{wrapped:?}");
        }
    }
}
