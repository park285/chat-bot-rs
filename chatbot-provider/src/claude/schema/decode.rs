use serde_json::{Map, Value};

use super::field::{self, Field, Kind};
use super::{Entry, Fields, Node, Slot, StringLists, SubMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Invalid;

type Decoded<T> = Result<T, Invalid>;

pub fn node(value: &Value) -> Decoded<Option<Node>> {
    match value {
        Value::Null => Ok(None),
        Value::Bool(flag) => Ok(Some(Node::Bool(*flag))),
        Value::Object(members) => fields(members).map(|fields| Some(Node::Object(fields))),
        _ => Err(Invalid),
    }
}

fn fields(members: &Map<String, Value>) -> Decoded<Fields> {
    let mut decoded = Fields::new();
    for (key, value) in members {
        if let Some(field) = field::lookup(key) {
            assign(&mut decoded, field, value)?;
        }
    }
    Ok(decoded)
}

fn assign(decoded: &mut Fields, field: Field, value: &Value) -> Decoded<()> {
    if value.is_null() && matches!(field.kind, Kind::Str | Kind::Bool | Kind::Number) {
        return Ok(());
    }
    match slot(field.kind, value)? {
        Some(slot) => decoded.insert(field, slot),
        None => decoded.remove(&field),
    };
    Ok(())
}

fn slot(kind: Kind, value: &Value) -> Decoded<Option<Slot>> {
    if value.is_null() {
        return Ok(None);
    }
    match kind {
        Kind::Str => text(value).map(|text| (!text.is_empty()).then_some(Slot::Str(text))),
        Kind::Bool => value
            .as_bool()
            .ok_or(Invalid)
            .map(|flag| flag.then_some(Slot::True)),
        Kind::Uint => unsigned(value).map(|number| Some(Slot::Uint(number))),
        Kind::Number => number(value).map(|text| Some(Slot::Number(text))),
        Kind::Any => Ok(Some(Slot::Any(value.clone()))),
        Kind::AnyList => array(value).map(|items| Some(Slot::AnyList(items.to_vec()))),
        Kind::StrList => strings(value).map(|items| Some(Slot::StrList(items))),
        Kind::Sub => node(value).map(|node| node.map(Slot::Sub)),
        Kind::SubList => sub_list(value).map(|items| Some(Slot::SubList(items))),
        Kind::SubMap => sub_map(value).map(|items| Some(Slot::SubMap(items))),
        Kind::Ordered => ordered(value).map(|items| Some(Slot::Ordered(items))),
        Kind::StrListMap => string_lists(value).map(|items| Some(Slot::StrListMap(items))),
    }
}

fn text(value: &Value) -> Decoded<String> {
    value.as_str().map(str::to_owned).ok_or(Invalid)
}

fn unsigned(value: &Value) -> Decoded<u64> {
    let Value::Number(number) = value else {
        return Err(Invalid);
    };
    number.as_u64().ok_or(Invalid)
}

fn number(value: &Value) -> Decoded<String> {
    match value {
        Value::Number(number) => Ok(number.to_string()),
        Value::String(text) if is_number_literal(text) => Ok(text.clone()),
        _ => Err(Invalid),
    }
}

fn is_number_literal(text: &str) -> bool {
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = unsigned
        .split_once(['e', 'E'])
        .map_or((unsigned, None), |(mantissa, exponent)| {
            (mantissa, Some(exponent))
        });
    let (integer, fraction) = mantissa
        .split_once('.')
        .map_or((mantissa, None), |(integer, fraction)| {
            (integer, Some(fraction))
        });
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let integer_ok = integer == "0" || (digits(integer) && !integer.starts_with('0'));
    let exponent_ok = exponent
        .is_none_or(|exponent| digits(exponent.strip_prefix(['+', '-']).unwrap_or(exponent)));
    integer_ok && fraction.is_none_or(digits) && exponent_ok
}

fn array(value: &Value) -> Decoded<&[Value]> {
    value.as_array().map(Vec::as_slice).ok_or(Invalid)
}

fn object(value: &Value) -> Decoded<&Map<String, Value>> {
    value.as_object().ok_or(Invalid)
}

fn strings(value: &Value) -> Decoded<Vec<String>> {
    array(value)?
        .iter()
        .map(|item| match item {
            Value::Null => Ok(String::new()),
            other => text(other),
        })
        .collect()
}

fn sub_list(value: &Value) -> Decoded<Vec<Option<Node>>> {
    array(value)?.iter().map(node).collect()
}

fn sub_map(value: &Value) -> Decoded<SubMap> {
    object(value)?
        .iter()
        .map(|(key, item)| node(item).map(|node| (key.clone(), node)))
        .collect()
}

fn ordered(value: &Value) -> Decoded<Vec<Entry>> {
    object(value)?
        .iter()
        .map(|(key, item)| node(item).map(|node| (key.clone(), node)))
        .collect()
}

fn string_lists(value: &Value) -> Decoded<StringLists> {
    object(value)?
        .iter()
        .map(|(key, item)| {
            let list = if item.is_null() {
                None
            } else {
                Some(strings(item)?)
            };
            Ok((key.clone(), list))
        })
        .collect()
}
