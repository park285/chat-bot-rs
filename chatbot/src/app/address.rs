use std::io;
use std::net::{Ipv6Addr, SocketAddr, ToSocketAddrs};

use chatbot_platform::errorchain::Chain;

pub(super) fn resolve(address: &str) -> io::Result<SocketAddr> {
    if let Some(port) = address.strip_prefix(':') {
        let port = port.parse::<u16>().map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("listen address {address:?}: {error}", error = Chain(&error)),
            )
        })?;
        return Ok(SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)));
    }
    let mut candidates: Vec<SocketAddr> = address.to_socket_addrs()?.collect();
    candidates.sort_by_key(SocketAddr::is_ipv6);
    candidates.into_iter().next().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            format!("listen address {address:?} resolved to nothing"),
        )
    })
}
