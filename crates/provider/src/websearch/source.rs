#[cfg(test)]
mod tests;

use std::net::IpAddr;

use chatbot_platform::publicip::is_public_ip;
use chatbot_platform::weburl::{self, Authority};
use url::{Host, Url};

use super::MAX_SOURCE_URL_BYTES;

const MAX_HOSTNAME_BYTES: usize = 253;
const MAX_LABEL_BYTES: usize = 63;

pub fn valid_source_url(url: &str) -> bool {
    public_hostname(url).is_some()
}

pub(super) fn public_hostname(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > MAX_SOURCE_URL_BYTES || weburl::repairable(raw) {
        return None;
    }
    let url = Url::parse(raw)
        .ok()
        .filter(|url| url.scheme() == "https" && weburl::escapes_valid(url.path()))?;
    let typed = Authority::of(raw).filter(|authority| authority.userinfo.is_none())?;
    let public = match url.host()? {
        Host::Ipv4(address) => public_address(IpAddr::V4(address), typed.host),
        Host::Ipv6(address) => public_address(IpAddr::V6(address), typed.host),
        Host::Domain(domain) => public_domain(domain, typed.host),
    };
    public.then(|| typed.host.to_owned())
}

pub(super) fn fragment_unescapes(url: &str) -> bool {
    url.split_once('#')
        .is_none_or(|(_, fragment)| weburl::escapes_valid(fragment))
}

fn public_address(address: IpAddr, typed: &str) -> bool {
    typed.parse::<IpAddr>() == Ok(address) && is_public_ip(address)
}

fn public_domain(domain: &str, typed: &str) -> bool {
    let name = domain.strip_suffix('.').unwrap_or(domain);
    domain.eq_ignore_ascii_case(typed) && !local_name(name) && valid_hostname(name)
}

fn local_name(hostname: &str) -> bool {
    match hostname.rsplit_once('.') {
        Some((_, last)) => matches!(last, "localhost" | "local"),
        None => hostname == "localhost",
    }
}

fn valid_hostname(hostname: &str) -> bool {
    hostname.len() <= MAX_HOSTNAME_BYTES
        && hostname.split('.').all(|label| {
            let bytes = label.as_bytes();
            !bytes.is_empty()
                && bytes.len() <= MAX_LABEL_BYTES
                && bytes.first() != Some(&b'-')
                && bytes.last() != Some(&b'-')
                && bytes
                    .iter()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
        })
}
