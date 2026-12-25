use std::fmt::Write as _;

use chatbot_platform::jsonwrite::{write_string, write_value};
use serde_json::Value;

use super::{Fields, Node, Slot};

pub fn encode(node: &Node) -> String {
    let mut out = String::new();
    write_node(&mut out, node);
    out
}

pub fn extra(slot: &Slot) -> String {
    match slot {
        Slot::Str(text) | Slot::Number(text) => text.clone(),
        Slot::True => "true".to_owned(),
        Slot::Uint(count) => count.to_string(),
        Slot::Any(value) => verb(value),
        other => {
            let mut out = String::new();
            write_slot(&mut out, other);
            out
        }
    }
}

fn verb(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => {
            chatbot_platform::numeric::format_g(number.as_f64().unwrap_or_default())
        }
        other => other.to_string(),
    }
}

fn write_node(out: &mut String, node: &Node) {
    match node {
        Node::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Node::Object(fields) if fields.is_empty() => out.push_str("true"),
        Node::Object(fields) => write_fields(out, fields),
    }
}

fn write_optional(out: &mut String, node: Option<&Node>) {
    match node {
        Some(node) => write_node(out, node),
        None => out.push_str("null"),
    }
}

fn write_fields(out: &mut String, fields: &Fields) {
    out.push('{');
    let mut first = true;
    for (field, slot) in fields.iter().filter(|(_, slot)| !omitted(slot)) {
        if !first {
            out.push(',');
        }
        first = false;
        write_string(out, field.name);
        out.push(':');
        write_slot(out, slot);
    }
    out.push('}');
}

const fn omitted(slot: &Slot) -> bool {
    match slot {
        Slot::AnyList(items) => items.is_empty(),
        Slot::StrList(items) => items.is_empty(),
        Slot::SubList(items) => items.is_empty(),
        Slot::SubMap(items) => items.is_empty(),
        Slot::StrListMap(items) => items.is_empty(),
        _ => false,
    }
}

fn write_slot(out: &mut String, slot: &Slot) {
    match slot {
        Slot::Str(text) => write_string(out, text),
        Slot::True => out.push_str("true"),
        Slot::Uint(count) => write!(out, "{count}").expect("write to string"),
        Slot::Number(text) => out.push_str(text),
        Slot::Any(value) => write_value(out, value),
        Slot::AnyList(items) => write_list(out, items, write_value),
        Slot::StrList(items) => write_list(out, items, |out, item| write_string(out, item)),
        Slot::Sub(node) => write_node(out, node),
        Slot::SubList(items) => write_list(out, items, |out, item| {
            write_optional(out, item.as_ref());
        }),
        Slot::SubMap(items) => write_entries(out, items.iter(), |out, item| {
            write_optional(out, item.as_ref());
        }),
        Slot::Ordered(items) => write_entries(
            out,
            items.iter().map(|(key, item)| (key, item)),
            |out, item| write_optional(out, item.as_ref()),
        ),
        Slot::StrListMap(items) => write_entries(out, items.iter(), |out, item| match item {
            Some(list) => write_list(out, list, |out, text| write_string(out, text)),
            None => out.push_str("null"),
        }),
    }
}

fn write_list<T>(out: &mut String, items: &[T], mut each: impl FnMut(&mut String, &T)) {
    out.push('[');
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        each(out, item);
    }
    out.push(']');
}

fn write_entries<'a, T: 'a>(
    out: &mut String,
    entries: impl Iterator<Item = (&'a String, &'a T)>,
    mut each: impl FnMut(&mut String, &T),
) {
    out.push('{');
    for (index, (key, item)) in entries.enumerate() {
        if index > 0 {
            out.push(',');
        }
        write_string(out, key);
        out.push(':');
        each(out, item);
    }
    out.push('}');
}
