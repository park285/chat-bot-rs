use std::io;
use std::net::SocketAddr;

use chatbot_platform::publicip::is_public_ip;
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
