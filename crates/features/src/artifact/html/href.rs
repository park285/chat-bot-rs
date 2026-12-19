#[cfg(test)]
mod tests;

use chatbot_platform::weburl;
use url::Url;

const UPPER_HEX: &[u8; 16] = b"0123456789ABCDEF";
const ENCODED_PCHARS: &[u8] = b"!$&'()*+,;=:@[]%";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Component {
    Path,
    Fragment,
}

pub(super) fn safe_url(raw: &str, attribute: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if attribute == "href" && raw.len() > 1 && raw.starts_with('#') {
        return Some(raw.to_owned());
    }
    if weburl::repairable(raw) {
        return None;
    }
    let (reference, fragment) = match raw.split_once('#') {
        Some((reference, fragment)) => (reference, fragment),
        None => (raw, ""),
    };
    let (scheme, rest) = reference.split_once(':')?;
    let scheme = scheme.to_ascii_lowercase();
    let mut output = match scheme.as_str() {
        "https" => format!("https:{}", hierarchical(rest)?),
        "mailto" if attribute == "href" && !rest.starts_with('/') => format!("mailto:{rest}"),
        _ => return None,
    };
    if !fragment.is_empty() {
        output.push('#');
        output.push_str(&serialized(fragment, Component::Fragment)?);
    }
    resolves_to(&output, &scheme).then_some(output)
}

fn hierarchical(rest: &str) -> Option<String> {
    let after = rest.strip_prefix("//")?;
    let (before_query, query) = match after.split_once('?') {
        Some((before_query, query)) => (before_query, Some(query)),
        None => (after, None),
    };
    let (authority, path) =
        before_query.split_at(before_query.find('/').unwrap_or(before_query.len()));
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let mut output = format!(
        "//{}{}",
        host(authority)?,
        serialized(path, Component::Path)?
    );
    if let Some(query) = query {
        output.push('?');
        output.push_str(query);
    }
    Some(output)
}

fn resolves_to(output: &str, scheme: &str) -> bool {
    Url::parse(output).is_ok_and(|url| {
        url.scheme() == scheme
            && (scheme != "https"
                || (url.host().is_some() && url.username().is_empty() && url.password().is_none()))
    })
}

fn host(authority: &str) -> Option<String> {
    let decoded = weburl::decoded_host(authority)?;
    let mut output = String::with_capacity(decoded.len());
    for byte in decoded.bytes() {
        if !byte.is_ascii() {
            push_escaped(&mut output, byte);
        } else if host_byte(byte) {
            output.push(char::from(byte));
        } else {
            return None;
        }
    }
    Some(output)
}

const fn host_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'-' | b'.'
                | b'_'
                | b'~'
                | b'!'
                | b'$'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b';'
                | b'='
                | b':'
                | b'['
                | b']'
        )
}

fn serialized(raw: &str, component: Component) -> Option<String> {
    let decoded = weburl::percent_decode(raw)?;
    if raw
        .bytes()
        .all(|byte| ENCODED_PCHARS.contains(&byte) || !should_escape(byte, component))
    {
        return Some(raw.to_owned());
    }
    let mut output = String::with_capacity(decoded.len() * 3);
    for byte in decoded {
        if should_escape(byte, component) {
            push_escaped(&mut output, byte);
        } else {
            output.push(char::from(byte));
        }
    }
    Some(output)
}

fn push_escaped(output: &mut String, byte: u8) {
    output.push('%');
    output.push(char::from(UPPER_HEX[usize::from(byte >> 4)]));
    output.push(char::from(UPPER_HEX[usize::from(byte & 15)]));
}

const fn should_escape(byte: u8, component: Component) -> bool {
    match byte {
        b'-' | b'_' | b'.' | b'~' | b'$' | b'&' | b'+' | b',' | b'/' | b':' | b';' | b'='
        | b'@' => false,
        b'?' | b'!' | b'(' | b')' | b'*' => matches!(component, Component::Path),
        _ => !byte.is_ascii_alphanumeric(),
    }
}
