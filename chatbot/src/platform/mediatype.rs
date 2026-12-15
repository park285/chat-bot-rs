use std::collections::HashMap;

use thiserror::Error;

use crate::platform::plaintext;

pub const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

type Parameter<'a> = (String, Vec<u8>, &'a str);
type Consumed<'a> = (Vec<u8>, &'a str);

const TSPECIALS: &[u8] = b"()<>@,;:\\\"/[]?=";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("invalid media type")]
pub struct InvalidMediaType;

pub fn parse_media_type(value: &str) -> Result<String, InvalidMediaType> {
    let base = value.split_once(';').map_or(value, |(base, _)| base);
    let media_type = plaintext::lower(base).trim().to_owned();
    if !valid_media_type(&media_type) {
        return Err(InvalidMediaType);
    }
    let mut params: HashMap<String, Vec<u8>> = HashMap::new();
    let mut rest = &value[base.len()..];
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return Ok(media_type);
        }
        let Some((key, parameter, next)) = consume_parameter(rest) else {
            return if rest.trim() == ";" {
                Ok(media_type)
            } else {
                Err(InvalidMediaType)
            };
        };
        if params
            .get(&key)
            .is_some_and(|existing| *existing != parameter)
        {
            return Err(InvalidMediaType);
        }
        params.insert(key, parameter);
        rest = next;
    }
}

fn is_token_byte(byte: u8) -> bool {
    byte > 0x20 && byte < 0x7f && !TSPECIALS.contains(&byte)
}

fn consume_token(text: &str) -> (&str, &str) {
    let end = text
        .bytes()
        .position(|byte| !is_token_byte(byte))
        .unwrap_or(text.len());
    text.split_at(end)
}

fn valid_media_type(media_type: &str) -> bool {
    let (kind, rest) = consume_token(media_type);
    if kind.is_empty() {
        return false;
    }
    if rest.is_empty() {
        return true;
    }
    let Some(rest) = rest.strip_prefix('/') else {
        return false;
    };
    let (subtype, rest) = consume_token(rest);
    !subtype.is_empty() && rest.is_empty()
}

fn consume_parameter(text: &str) -> Option<Parameter<'_>> {
    let rest = text.trim_start().strip_prefix(';')?.trim_start();
    let (key, rest) = consume_token(rest);
    if key.is_empty() {
        return None;
    }
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    let (parameter, rest) = consume_value(rest)?;
    Some((key.to_ascii_lowercase(), parameter, rest))
}

fn consume_value(text: &str) -> Option<Consumed<'_>> {
    let Some(quoted) = text.strip_prefix('"') else {
        let (token, rest) = consume_token(text);
        return (!token.is_empty()).then(|| (token.as_bytes().to_vec(), rest));
    };
    let bytes = quoted.as_bytes();
    let mut value = Vec::new();
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        match byte {
            b'"' => return Some((value, &quoted[index + 1..])),
            b'\\'
                if bytes
                    .get(index + 1)
                    .is_some_and(|next| TSPECIALS.contains(next)) =>
            {
                value.push(bytes[index + 1]);
                index += 2;
                continue;
            }
            b'\r' | b'\n' => return None,
            _ => value.push(byte),
        }
        index += 1;
    }
    None
}

#[cfg(test)]
mod tests;
