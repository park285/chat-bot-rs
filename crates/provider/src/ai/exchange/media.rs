const EVENT_STREAM: &str = "text/event-stream";
const TSPECIALS: &[u8] = b"()<>@,;:\\\"/[]?=";

pub fn media_type(value: &str) -> Option<String> {
    let base = value.split(';').next().unwrap_or_default().trim();
    let (kind, rest) = token(base);
    if kind.is_empty() {
        return None;
    }
    if !rest.is_empty() {
        let (subtype, rest) = token(rest.strip_prefix('/')?);
        if subtype.is_empty() || !rest.is_empty() {
            return None;
        }
    }
    Some(base.to_ascii_lowercase())
}

pub fn is_json(value: &str) -> bool {
    media_type(value)
        .is_some_and(|kind| kind.contains("application/json") || kind.ends_with("+json"))
}

pub fn is_event_stream(value: &str) -> bool {
    let (base, params) = value.split_at(value.find(';').unwrap_or(value.len()));
    base.trim().eq_ignore_ascii_case(EVENT_STREAM) && params_parse(params)
}

struct Param<'a> {
    key: String,
    value: String,
    rest: &'a str,
}

fn params_parse(mut rest: &str) -> bool {
    let mut seen: Vec<(String, String)> = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return true;
        }
        let Some(param) = param(rest) else {
            return rest.trim() == ";";
        };
        if seen
            .iter()
            .any(|(key, value)| *key == param.key && *value != param.value)
        {
            return false;
        }
        seen.push((param.key, param.value));
        rest = param.rest;
    }
}

fn param(text: &str) -> Option<Param<'_>> {
    let rest = text.trim_start().strip_prefix(';')?.trim_start();
    let (key, rest) = token(rest);
    if key.is_empty() {
        return None;
    }
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    let (value, after) = value(rest);
    if value.is_empty() && after.len() == rest.len() {
        return None;
    }
    Some(Param {
        key: key.to_ascii_lowercase(),
        value,
        rest: after,
    })
}

fn value(text: &str) -> (String, &str) {
    let Some(quoted) = text.strip_prefix('"') else {
        let (token, rest) = token(text);
        return (token.to_owned(), rest);
    };
    let bytes = quoted.as_bytes();
    let mut buffer = Vec::new();
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'"' => {
                return (
                    String::from_utf8_lossy(&buffer).into_owned(),
                    &quoted[index + 1..],
                );
            }
            b'\\'
                if bytes
                    .get(index + 1)
                    .is_some_and(|next| TSPECIALS.contains(next)) =>
            {
                index += 1;
                buffer.push(bytes[index]);
            }
            b'\r' | b'\n' => return (String::new(), text),
            _ => buffer.push(byte),
        }
        index += 1;
    }
    (String::new(), text)
}

fn token(text: &str) -> (&str, &str) {
    text.split_at(
        text.bytes()
            .position(|byte| !is_token(byte))
            .unwrap_or(text.len()),
    )
}

fn is_token(byte: u8) -> bool {
    byte > b' ' && byte < 0x7f && !TSPECIALS.contains(&byte)
}
