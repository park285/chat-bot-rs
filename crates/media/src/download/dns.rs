use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

pub struct PublicDnsResolver;

impl Resolve for PublicDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs = tokio::net::lookup_host((host.as_str(), 0)).await?;
            let public = filter_public_addrs(addrs)?;
            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}

pub(super) fn filter_public_addrs(
    addrs: impl IntoIterator<Item = SocketAddr>,
) -> io::Result<Vec<SocketAddr>> {
    let mut public = Vec::new();
    for mut addr in addrs {
        let canonical = addr.ip().to_canonical();
        if !is_public_ip(canonical) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "media download resolved to non-public address",
            ));
        }
        addr.set_ip(canonical);
        public.push(addr);
    }
    if public.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "media download DNS returned no addresses",
        ));
    }
    Ok(public)
}

pub const fn is_public_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

const fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let non_public = a == 0
        || a == 10
        || (a == 100 && matches!(b, 64..=127))
        || a == 127
        || (a == 169 && b == 254)
        || (a == 172 && matches!(b, 16..=31))
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 192 && b == 88 && c == 99)
        || (a == 192 && b == 168)
        || (a == 198 && matches!(b, 18..=19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 224;
    !non_public
}

const fn is_public_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    let unspecified = ip.is_unspecified();
    let loopback = ip.is_loopback();
    let multicast = (s[0] & 0xff00) == 0xff00;
    let unique_local = (s[0] & 0xfe00) == 0xfc00;
    let link_local = (s[0] & 0xffc0) == 0xfe80;
    let site_local = (s[0] & 0xffc0) == 0xfec0;
    let documentation = s[0] == 0x2001 && s[1] == 0x0db8;
    let discard = s[0] == 0x0100 && s[1] == 0 && s[2] == 0 && s[3] == 0;
    let nat64 = s[0] == 0x0064 && s[1] == 0xff9b && (s[2] == 0 || s[2] == 0x0001);
    let teredo = s[0] == 0x2001 && s[1] == 0;
    let benchmarking = s[0] == 0x2001 && s[1] == 0x0002 && s[2] == 0;
    let orchid = s[0] == 0x2001 && matches!(s[1], 0x0010..=0x002f);
    !(unspecified
        || loopback
        || multicast
        || unique_local
        || link_local
        || site_local
        || documentation
        || discard
        || nat64
        || teredo
        || benchmarking
        || orchid)
}
