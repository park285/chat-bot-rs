use std::collections::BTreeMap;

use super::field::named;
use super::{Fields, Node, Slot, render};

const STRING_FORMATS: [&str; 10] = [
    "date-time",
    "time",
    "date",
    "duration",
    "email",
    "hostname",
    "uri",
    "ipv4",
    "ipv6",
    "uuid",
];

type Extras = BTreeMap<&'static str, Slot>;

pub fn apply(node: &mut Node) {
    if let Node::Object(fields) = node {
        schema(fields);
    }
}

fn schema(fields: &mut Fields) {
    let reference = named("$ref");
    if let Some(slot) = fields.remove(&reference) {
        fields.clear();
        fields.insert(reference, slot);
        return;
    }
    let mut extras = unsupported(fields);
    definitions(fields);
    any_of(fields);
    all_of(fields);
    if untyped(fields) {
        fields.clear();
        return;
    }
    match fields.get(&named("type")) {
        Some(Slot::Str(kind)) if kind == "object" => object(fields),
        Some(Slot::Str(kind)) if kind == "string" => string(fields, &mut extras),
        Some(Slot::Str(kind)) if kind == "array" => array(fields, &mut extras),
        _ => {}
    }
    describe(fields, &extras);
}

fn unsupported(fields: &mut Fields) -> Extras {
    let (supported, unsupported): (Fields, Fields) = std::mem::take(fields)
        .into_iter()
        .partition(|(field, _)| field.supported);
    *fields = supported;
    unsupported
        .into_iter()
        .map(|(field, slot)| (field.name, slot))
        .collect()
}

fn definitions(fields: &mut Fields) {
    if let Some(Slot::SubMap(definitions)) = fields.get_mut(&named("$defs")) {
        definitions.values_mut().flatten().for_each(apply);
    }
}

fn any_of(fields: &mut Fields) {
    let any = named("anyOf");
    if let Some(Slot::SubList(one)) = fields.remove(&named("oneOf"))
        && !one.is_empty()
        && list_len(fields.get(&any)) == 0
    {
        fields.insert(any, Slot::SubList(one));
    }
    if let Some(Slot::SubList(variants)) = fields.get_mut(&any)
        && !variants.is_empty()
    {
        let kept = variants
            .drain(..)
            .flatten()
            .filter_map(|mut variant| {
                apply(&mut variant);
                (!variant.is_zero()).then_some(Some(variant))
            })
            .collect();
        *variants = kept;
    }
}

fn all_of(fields: &mut Fields) {
    if let Some(Slot::SubList(variants)) = fields.get_mut(&named("allOf")) {
        variants.iter_mut().flatten().for_each(apply);
    }
}

fn untyped(fields: &Fields) -> bool {
    !fields.contains_key(&named("type"))
        && list_len(fields.get(&named("anyOf"))) == 0
        && list_len(fields.get(&named("allOf"))) == 0
        && list_len(fields.get(&named("enum"))) == 0
        && !fields.contains_key(&named("const"))
}

const fn list_len(slot: Option<&Slot>) -> usize {
    match slot {
        Some(Slot::SubList(items)) => items.len(),
        Some(Slot::AnyList(items)) => items.len(),
        _ => 0,
    }
}

fn object(fields: &mut Fields) {
    let properties = named("properties");
    let additional = named("additionalProperties");
    if let Some(Slot::Ordered(entries)) = fields.get_mut(&properties) {
        entries
            .iter_mut()
            .filter_map(|(_, node)| node.as_mut())
            .for_each(apply);
        fields.insert(additional, Slot::Sub(Node::Bool(false)));
    } else if let Some(Slot::Sub(node)) = fields.get_mut(&additional) {
        apply(node);
    } else {
        fields.insert(properties, Slot::Ordered(Vec::new()));
        fields.insert(additional, Slot::Sub(Node::Bool(false)));
    }
}

fn string(fields: &mut Fields, extras: &mut Extras) {
    let format = named("format");
    if let Some(Slot::Str(value)) = fields.get(&format)
        && !STRING_FORMATS.contains(&value.as_str())
        && let Some(slot) = fields.remove(&format)
    {
        extras.insert(format.name, slot);
    }
}

fn array(fields: &mut Fields, extras: &mut Extras) {
    if let Some(Slot::Sub(items)) = fields.get_mut(&named("items")) {
        apply(items);
    }
    let min_items = named("minItems");
    if let Some(Slot::Uint(count)) = fields.get(&min_items)
        && *count > 1
        && let Some(slot) = fields.remove(&min_items)
    {
        extras.insert(min_items.name, slot);
    }
}

fn describe(fields: &mut Fields, extras: &Extras) {
    if extras.is_empty() {
        return;
    }
    let parts: Vec<String> = extras
        .iter()
        .map(|(name, slot)| format!("{name}: {}", render::extra(slot)))
        .collect();
    let summary = format!("{{{}}}", parts.join(", "));
    let description = named("description");
    let text = match fields.remove(&description) {
        Some(Slot::Str(existing)) => format!("{existing}\n\n{summary}"),
        _ => summary,
    };
    fields.insert(description, Slot::Str(text));
}
