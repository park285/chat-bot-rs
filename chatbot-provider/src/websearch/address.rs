use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const UNSAFE_V4: [(u32, u32); 15] = [
    (0x0000_0000, 8),
    (0x0a00_0000, 8),
    (0x6440_0000, 10),
    (0x7f00_0000, 8),
    (0xa9fe_0000, 16),
    (0xac10_0000, 12),
    (0xc000_0000, 24),
    (0xc000_0200, 24),
    (0xc058_6300, 24),
    (0xc0a8_0000, 16),
    (0xc612_0000, 15),
    (0xc633_6400, 24),
    (0xcb00_7100, 24),
    (0xe000_0000, 4),
    (0xf000_0000, 4),
];

const UNSAFE_V6: [(u128, u32); 7] = [
    (0x0064_ff9b_0001 << 80, 48),
    (0x0100 << 112, 64),
    (0x2001 << 112, 23),
    (0x2001_0db8 << 96, 32),
    (0xfc00 << 112, 7),
    (0xfe80 << 112, 10),
    (0xff00 << 112, 8),
];

const LOOPBACK_V4: (u32, u32) = (0x7f00_0000, 8);
const MULTICAST_V4: (u32, u32) = (0xe000_0000, 4);
const LINK_LOCAL_V4: (u32, u32) = (0xa9fe_0000, 16);
const MULTICAST_V6: (u128, u32) = (0xff00 << 112, 8);
const LINK_LOCAL_V6: (u128, u32) = (0xfe80 << 112, 10);

pub(super) fn is_unsafe_source(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => unsafe_v4(address),
        IpAddr::V6(address) => address
            .to_ipv4_mapped()
            .map_or_else(|| unsafe_v6(address), unsafe_v4),
    }
}

fn unsafe_v4(address: Ipv4Addr) -> bool {
    let bits = address.to_bits();
    let global_unicast = bits != 0
        && bits != u32::MAX
        && ![LOOPBACK_V4, MULTICAST_V4, LINK_LOCAL_V4]
            .into_iter()
            .any(|prefix| within_v4(bits, prefix));
    !global_unicast || UNSAFE_V4.into_iter().any(|prefix| within_v4(bits, prefix))
}

fn unsafe_v6(address: Ipv6Addr) -> bool {
    let bits = address.to_bits();
    let global_unicast = bits > 1
        && ![MULTICAST_V6, LINK_LOCAL_V6]
            .into_iter()
            .any(|prefix| within_v6(bits, prefix));
    !global_unicast || UNSAFE_V6.into_iter().any(|prefix| within_v6(bits, prefix))
}

const fn within_v4(bits: u32, (network, length): (u32, u32)) -> bool {
    match (bits ^ network).checked_shr(32 - length) {
        Some(rest) => rest == 0,
        None => true,
    }
}

const fn within_v6(bits: u128, (network, length): (u128, u32)) -> bool {
    match (bits ^ network).checked_shr(128 - length) {
        Some(rest) => rest == 0,
        None => true,
    }
}
