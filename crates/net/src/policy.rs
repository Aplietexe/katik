//! Which destinations are public. Every connection of a visit passes this check.

use std::net::IpAddr;

/// False for this computer, its networks and any address that isn't globally reachable.
pub fn is_public(address: IpAddr) -> bool {
    let _ = address;
    todo!()
}
