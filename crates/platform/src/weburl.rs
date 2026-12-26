#[cfg(test)]
mod tests;

use thiserror::Error;
use url::{Host, ParseError, Url};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum Rejection {
    #[error(
        "URL contains whitespace, control characters or backslashes that parsing would rewrite"
    )]
    Repairable,
    #[error("invalid URL escape")]
    InvalidEscape,
    #[error("URL host must not be percent-encoded")]
    EncodedHost,
    #[error("URL host must be written as the parser reads it")]
    RewrittenHost,
    #[error("URL path must not contain dot segments")]
    DotSegment,
    #[error("parse URL")]
    Parse(#[source] ParseError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum EndpointError {
    #[error("validate URL")]
    Rejected(#[source] Rejection),
    #[error("URL must be an absolute http(s) URL with a host")]
    NotHttp,
    #[error("URL must not carry credentials")]
    Credentials,
    #[error("URL must not carry a query or fragment")]
    QueryOrFragment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Authority<'a> {
    pub userinfo: Option<&'a str>,
    pub host: &'a str,
    pub port: Option<&'a str>,
}

impl<'a> Authority<'a> {
    pub fn of(raw: &'a str) -> Option<Self> {
        let rest = raw[scheme(raw)?.len() + 1..]
            .strip_prefix("//")
            .filter(|rest| !rest.starts_with(['/', '\\']))?;
        let end = rest
            .bytes()
            .position(|byte| matches!(byte, b'/' | b'\\' | b'?' | b'#'))
            .unwrap_or(rest.len());
        let authority = &rest[..end];
        let (userinfo, host_port) = match authority.rsplit_once('@') {
            Some((userinfo, host_port)) => (Some(userinfo), host_port),
            None => (None, authority),
        };
        let (host, port) = split_port(host_port);
        Some(Self {
            userinfo,
            host,
            port,
        })
    }

    pub fn has_port(&self) -> bool {
        self.port.is_some_and(|port| !port.is_empty())
    }

    pub fn port_is_numeric(&self) -> bool {
        self.port
            .and_then(|port| port.rsplit(':').next())
            .is_none_or(|last| last.bytes().all(|byte| byte.is_ascii_digit()))
    }
}

pub fn scheme(raw: &str) -> Option<&str> {
    let (scheme, _) = raw.split_once(':')?;
    let valid = scheme.starts_with(|first: char| first.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'));
    valid.then_some(scheme)
}

pub fn relative_with_colon(raw: &str) -> bool {
    raw.split(['/', '?', '#'])
        .next()
        .is_some_and(|segment| segment.contains(':'))
}

fn split_port(host_port: &str) -> (&str, Option<&str>) {
    if let Some(bracketed) = host_port.strip_prefix('[') {
        return bracketed
            .split_once(']')
            .map_or((bracketed, None), |(host, rest)| {
                (host, rest.strip_prefix(':'))
            });
    }
    host_port
        .split_once(':')
        .map_or((host_port, None), |(host, port)| (host, Some(port)))
}

pub fn repairable(raw: &str) -> bool {
    let rewritten = |byte: u8| byte.is_ascii_control() || byte == b'\\';
    let (blocks, tail) = raw.as_bytes().as_chunks::<16>();
    raw.starts_with(' ')
        || raw.ends_with(' ')
        || blocks
            .iter()
            .any(|block| block.map(rewritten) != [false; 16])
        || tail.iter().copied().any(rewritten)
}

pub fn escapes_valid(mut text: &str) -> bool {
    while let Some((_, escaped)) = text.split_once('%') {
        let Some([high, low]) = escaped.as_bytes().first_chunk() else {
            return false;
        };
        if !high.is_ascii_hexdigit() || !low.is_ascii_hexdigit() {
            return false;
        }
        text = &escaped[2..];
    }
    true
}

fn host_as_typed(url: &Url, typed: &str) -> bool {
    match url.host() {
        Some(Host::Domain(domain)) => {
            domain.eq_ignore_ascii_case(typed)
                && domain
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_'))
        }
        Some(Host::Ipv4(address)) => address.to_string() == typed,
        Some(Host::Ipv6(_)) => true,
        None => false,
    }
}

pub fn components_decodable(url: &Url) -> bool {
    escapes_valid(url.username())
        && url.password().is_none_or(escapes_valid)
        && escapes_valid(url.path())
        && url.fragment().is_none_or(escapes_valid)
}

pub fn decoded_host(typed: &str) -> Option<String> {
    let ascii_escape = typed.split('%').skip(1).any(|escaped| {
        escaped
            .get(..2)
            .is_some_and(|digits| digits != "25" && digits < "80")
    });
    if ascii_escape {
        return None;
    }
    String::from_utf8(percent_decode(typed)?).ok()
}

pub fn percent_decode(text: &str) -> Option<Vec<u8>> {
    let mut decoded = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        if byte != b'%' {
            decoded.push(byte);
            continue;
        }
        let (&[high, low], tail) = tail.split_first_chunk::<2>()?;
        decoded.push(hex_value(high)? << 4 | hex_value(low)?);
        rest = tail;
    }
    Some(decoded)
}

const fn hex_value(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

pub fn parse_strict(raw: &str) -> Result<Url, Rejection> {
    if repairable(raw) || raw.contains(' ') {
        return Err(Rejection::Repairable);
    }
    if !escapes_valid(raw) {
        return Err(Rejection::InvalidEscape);
    }
    let url = Url::parse(raw).map_err(Rejection::Parse)?;
    if Authority::of(raw).is_some_and(|authority| authority.host.contains('%')) {
        return Err(Rejection::EncodedHost);
    }
    Ok(url)
}

fn has_dot_segment(raw: &str) -> bool {
    let end = raw.find(['?', '#']).unwrap_or(raw.len());
    raw[..end].split_once("//").is_some_and(|(_, rest)| {
        rest.split('/')
            .skip(1)
            .any(|segment| matches!(percent_decode(segment).as_deref(), Some(b"." | b"..")))
    })
}

pub fn http_endpoint(raw: &str) -> Result<Url, EndpointError> {
    let url = match parse_strict(raw) {
        Ok(url) => url,
        Err(Rejection::Parse(ParseError::RelativeUrlWithoutBase)) => {
            return Err(EndpointError::NotHttp);
        }
        Err(rejection) => return Err(EndpointError::Rejected(rejection)),
    };
    let authority = Authority::of(raw)
        .filter(|authority| !authority.host.is_empty() && matches!(url.scheme(), "http" | "https"))
        .ok_or(EndpointError::NotHttp)?;
    if !host_as_typed(&url, authority.host) {
        return Err(EndpointError::Rejected(Rejection::RewrittenHost));
    }
    if has_dot_segment(raw) {
        return Err(EndpointError::Rejected(Rejection::DotSegment));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(EndpointError::QueryOrFragment);
    }
    if authority.userinfo.is_some() {
        return Err(EndpointError::Credentials);
    }
    Ok(url)
}
