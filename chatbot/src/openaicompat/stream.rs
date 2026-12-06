#[cfg(test)]
mod tests;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::error::{Error, Malformed};
use super::wire::{Checked, CheckedText, deserialize_checked_text};
use crate::platform::jsonstrict::{self, JsonObject};
use crate::platform::sse::Event;

pub const MAX_TEXT_BYTES: usize = 1 << 20;
pub const OUTPUT_TEXT_DELTA: &str = "response.output_text.delta";
pub const RESPONSE_COMPLETED: &str = "response.completed";
const DONE: &str = "[DONE]";
const BARE_ERROR: &str = "error";
const FAILURE_TYPES: [&str; 4] = [
    BARE_ERROR,
    "response.error",
    "response.failed",
    "response.incomplete",
];
const MAX_FAILURE_CODE_BYTES: usize = 64;
const REFUSAL_CODES: [&str; 2] = ["moderation_blocked", "image_content_policy_violation"];

pub struct EnvelopeView<'a> {
    pub kind: Option<&'a str>,
    pub delta: Option<&'a Value>,
    pub error: Option<&'a Value>,
}

pub trait Handler {
    type Packet: DeserializeOwned;

    fn view(packet: &Self::Packet) -> EnvelopeView<'_>;
    fn handles(&self, kind: &str) -> bool;
    fn handle(&mut self, kind: &str, packet: Self::Packet) -> Result<bool, Error>;
    fn failure(&mut self, payload: &[u8], code: Option<&str>);
}

#[cfg(test)]
#[derive(Default, Deserialize)]
pub struct Envelope {
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub delta: Option<Value>,
    #[serde(default)]
    pub error: Option<Value>,
}

#[cfg(test)]
impl Envelope {
    pub fn view(&self) -> EnvelopeView<'_> {
        EnvelopeView {
            kind: self.kind.as_deref(),
            delta: self.delta.as_ref(),
            error: self.error.as_ref(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Order {
    terminal: bool,
    done: bool,
}

impl Order {
    pub const fn terminal(self) -> bool {
        self.terminal
    }

    pub fn dispatch(&mut self, event: &Event, handler: &mut impl Handler) -> Result<(), Error> {
        let header = std::str::from_utf8(&event.event_type).map(str::trim);
        if std::str::from_utf8(&event.data).map(str::trim) == Ok(DONE) {
            if header != Ok("") || !self.terminal || self.done {
                return Err(Error::Malformed(Malformed::EventOrder));
            }
            self.done = true;
            return Ok(());
        }
        if self.terminal {
            return Err(Error::Malformed(Malformed::EventOrder));
        }
        self.terminal = process(header.ok(), &event.data, handler)?;
        Ok(())
    }
}

fn process<H: Handler>(
    header: Option<&str>,
    payload: &[u8],
    handler: &mut H,
) -> Result<bool, Error> {
    if let Some(kind) = header.filter(|kind| FAILURE_TYPES.contains(kind)) {
        return Err(fail(handler, kind, payload));
    }
    let packet = parse::<H::Packet>(payload).ok_or(Error::Malformed(Malformed::Event))?;
    let view = H::view(&packet);
    let kind = view.kind.unwrap_or_default().trim();
    if kind.is_empty() {
        return if matches!(view.error, Some(Value::Object(_))) {
            Err(fail(handler, BARE_ERROR, payload))
        } else {
            Err(Error::Malformed(Malformed::Event))
        };
    }
    if header.is_none_or(|header| !header.is_empty() && header != kind) {
        return Err(Error::Malformed(Malformed::Event));
    }
    if FAILURE_TYPES.contains(&kind) {
        return Err(fail(handler, kind, payload));
    }
    if handler.handles(kind) {
        let kind = kind.to_owned();
        return handler.handle(&kind, packet);
    }
    if payload.trim_ascii_start().first() == Some(&b'{') {
        Ok(false)
    } else {
        Err(Error::Malformed(Malformed::Event))
    }
}

pub fn parse<'a, T: Deserialize<'a>>(payload: &'a [u8]) -> Option<T> {
    jsonstrict::from_slice::<JsonObject<T>>(payload)
        .ok()
        .map(|JsonObject(value)| value)
}

fn fail<H: Handler>(handler: &mut H, kind: &str, payload: &[u8]) -> Error {
    let code = failure_code(payload);
    handler.failure(payload, code.as_deref());
    Error::StreamFailed(format_failure(kind, code.as_deref()))
}

pub fn format_failure(kind: &str, code: Option<&str>) -> String {
    code.map_or_else(|| kind.to_owned(), |code| format!("{kind} ({code})"))
}

pub fn refusal_from_code(code: Option<&str>) -> Option<String> {
    code.filter(|code| REFUSAL_CODES.contains(code))
        .map(str::to_owned)
}

#[cfg(test)]
pub fn refusal_code(payload: &[u8]) -> Option<String> {
    refusal_from_code(failure_code(payload).as_deref())
}

#[derive(Default, Deserialize)]
struct FailureEnvelope {
    #[serde(default, deserialize_with = "deserialize_checked_text")]
    code: CheckedText,
    #[serde(
        default,
        rename = "message",
        deserialize_with = "deserialize_checked_text"
    )]
    _message: CheckedText,
    #[serde(default)]
    error: Checked<Described>,
    #[serde(default)]
    response: Checked<FailureResponse>,
}

#[derive(Default, Deserialize)]
struct Described {
    #[serde(default, deserialize_with = "deserialize_checked_text")]
    code: CheckedText,
    #[serde(
        default,
        rename = "message",
        deserialize_with = "deserialize_checked_text"
    )]
    _message: CheckedText,
}

#[derive(Default, Deserialize)]
struct Coded {
    #[serde(default, deserialize_with = "deserialize_checked_text")]
    code: CheckedText,
}

#[derive(Default, Deserialize)]
struct FailureResponse {
    #[serde(default)]
    error: Checked<Coded>,
    #[serde(default)]
    incomplete_details: Checked<Incomplete>,
}

#[derive(Default, Deserialize)]
struct Incomplete {
    #[serde(default, deserialize_with = "deserialize_checked_text")]
    reason: CheckedText,
}

fn failure_code(payload: &[u8]) -> Option<String> {
    let envelope = parse::<FailureEnvelope>(payload)?;
    let response = envelope.response.into_option().unwrap_or_default();
    [
        envelope.code.into_option(),
        envelope
            .error
            .into_option()
            .and_then(|error| error.code.into_option()),
        response
            .error
            .into_option()
            .and_then(|error| error.code.into_option()),
        response
            .incomplete_details
            .into_option()
            .and_then(|details| details.reason.into_option()),
    ]
    .into_iter()
    .flatten()
    .find_map(|code| sanitize_code(&code))
}

pub fn code_from_error_value(code: Option<&str>, error: Option<&Value>) -> Option<String> {
    code.and_then(sanitize_code).or_else(|| {
        error
            .and_then(Value::as_object)
            .and_then(|map| map.get("code"))
            .and_then(Value::as_str)
            .and_then(sanitize_code)
    })
}

fn sanitize_code(code: &str) -> Option<String> {
    let code = code.trim();
    let valid = !code.is_empty()
        && code.len() <= MAX_FAILURE_CODE_BYTES
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'));
    valid.then(|| code.to_owned())
}

#[derive(Debug, Default)]
pub struct Bounded(String);

impl Bounded {
    pub fn push(&mut self, delta: &str) -> Result<(), Error> {
        if delta.len() > MAX_TEXT_BYTES - self.0.len() {
            return Err(Error::OutputTooLarge);
        }
        self.0.push_str(delta);
        Ok(())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

pub fn delta_text<'a>(view: &EnvelopeView<'a>) -> Result<&'a str, Error> {
    if view.kind != Some(OUTPUT_TEXT_DELTA) {
        return Err(Error::Malformed(Malformed::Delta));
    }
    match view.delta {
        None => Ok(""),
        Some(Value::String(delta)) => Ok(delta),
        Some(_) => Err(Error::Malformed(Malformed::Delta)),
    }
}
