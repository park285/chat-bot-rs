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

pub(super) fn public_hostname(raw: &str) -> Option<&str> {
    if raw.is_empty() || raw.len() > MAX_SOURCE_URL_BYTES || weburl::repairable(raw) {
        return None;
    }
    let url = Url::parse(raw)
        .ok()
        .filter(|url| url.scheme() == "https" && weburl::escapes_valid(url.path()))?;
    let host = url.host()?;
    if let Host::Domain(domain) = host
        && let Some((typed, rest)) = raw
            .strip_prefix("https://")
            .and_then(|authority| authority.split_at_checked(domain.len()))
        && matches!(rest.as_bytes().first(), None | Some(b'/' | b'?' | b'#'))
    {
        return public_domain(domain, typed).then_some(typed);
    }
    let typed = Authority::of(raw).filter(|authority| authority.userinfo.is_none())?;
    let public = match host {
        Host::Ipv4(address) => public_address(IpAddr::V4(address), typed.host),
        Host::Ipv6(address) => public_address(IpAddr::V6(address), typed.host),
        Host::Domain(domain) => public_domain(domain, typed.host),
    };
    public.then_some(typed.host)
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
    if name.len() > MAX_HOSTNAME_BYTES || (domain != typed && !domain.eq_ignore_ascii_case(typed)) {
        return false;
    }
    let mut labels = name.as_bytes().rsplit(|&byte| byte == b'.');
    let last = labels.next().unwrap_or_default();
    last != b"localhost"
        && (last != b"local" || name.len() == last.len())
        && valid_label(last)
        && labels.all(valid_label)
}

fn valid_label(label: &[u8]) -> bool {
    !label.is_empty()
        && label.len() <= MAX_LABEL_BYTES
        && label.first() != Some(&b'-')
        && label.last() != Some(&b'-')
        && label
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}
