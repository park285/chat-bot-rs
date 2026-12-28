mod href;

use chatbot_platform::plaintext;
use dom_query::{Attr, Document, NodeData, NodeRef, Tree};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::tokenizer::TokenizerOpts;
use html5ever::{ParseOpts, QualName, local_name, ns, parse_fragment};

use self::href::safe_url;
use super::{Error, MAX_STORED_BYTES};

const PREFIX: &str = r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src https: 'unsafe-inline'; style-src https: 'unsafe-inline'; img-src https:; font-src https:; media-src https:; connect-src 'none'; frame-src 'none'; worker-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"><style>body{max-width:960px;margin:40px auto;padding:0 20px;color:#1f2937;font:16px/1.65 system-ui,sans-serif}pre,code{font-family:ui-monospace,monospace}pre{overflow:auto;padding:16px;background:#f3f4f6;border-radius:8px}table{border-collapse:collapse;width:100%}th,td{border:1px solid #d1d5db;padding:8px;text-align:left}blockquote{margin-left:0;padding-left:16px;border-left:4px solid #d1d5db}a{color:#1d4ed8}</style></head><body>"#;
const SUFFIX: &str = "</body></html>";
const MAX_OPEN_ELEMENTS: usize = 512;
const PARSE_CHUNK_BYTES: usize = 4096;

const DROPPED_SUBTREES: [&str; 11] = [
    "base", "button", "embed", "form", "iframe", "input", "meta", "object", "option", "select",
    "textarea",
];
const VOID_TAGS: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
const SORTED_ATTRIBUTE_TAGS: [&str; 14] = [
    "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong", "tt", "u",
];

struct AttributeView<'a> {
    namespace: &'a str,
    key: &'a str,
    value: &'a str,
}

pub(super) fn sanitize(source: &str) -> Result<Vec<u8>, Error> {
    let dom = parse(source)?;
    let mut output = String::with_capacity(source.len() + PREFIX.len() + 32);
    output.push_str(PREFIX);
    for root in dom.root().children_it(false) {
        render_children(&mut output, &root);
    }
    output.push_str(SUFFIX);
    if output.len() > MAX_STORED_BYTES {
        return Err(Error::SanitizedTooLarge);
    }
    Ok(output.into_bytes())
}

fn parse(source: &str) -> Result<Document, Error> {
    let context = QualName::new(None, ns!(html), local_name!("div"));
    let options = ParseOpts {
        tokenizer: TokenizerOpts {
            discard_bom: false,
            ..TokenizerOpts::default()
        },
        ..ParseOpts::default()
    };
    let mut parser = parse_fragment(
        Document::fragment_sink(),
        options,
        context,
        Vec::new(),
        true,
    );
    let mut rest = source;
    while !rest.is_empty() {
        let (chunk, tail) = rest.split_at(rest.floor_char_boundary(PARSE_CHUNK_BYTES));
        parser.process(StrTendril::from_slice(chunk));
        if exceeds_open_elements(&parser.tokenizer.sink.sink.tree) {
            return Err(Error::TooManyOpenElements);
        }
        rest = tail;
    }
    let dom = parser.finish();
    if exceeds_open_elements(&dom.tree) {
        return Err(Error::TooManyOpenElements);
    }
    Ok(dom)
}

fn child_nodes<'a>(node: &NodeRef<'a>) -> Vec<NodeRef<'a>> {
    let template = node
        .element_ref()
        .and_then(|element| element.template_contents);
    template
        .and_then(|id| node.tree.get(&id))
        .unwrap_or(*node)
        .children()
}

fn exceeds_open_elements(tree: &Tree) -> bool {
    let mut pending: Vec<(NodeRef<'_>, usize)> = child_nodes(&tree.root())
        .into_iter()
        .map(|node| (node, 1))
        .collect();
    while let Some((node, depth)) = pending.pop() {
        if depth > MAX_OPEN_ELEMENTS {
            return true;
        }
        pending.extend(
            child_nodes(&node)
                .into_iter()
                .filter(NodeRef::is_element)
                .map(|child| (child, depth + 1)),
        );
    }
    false
}

fn render_children(output: &mut String, node: &NodeRef<'_>) {
    for child in child_nodes(node) {
        render_node(output, &child);
    }
}

fn render_node(output: &mut String, node: &NodeRef<'_>) {
    let rendered = node.query(|inner| match &inner.data {
        NodeData::Text { contents } => {
            escape_html(output, contents);
            true
        }
        _ => false,
    });
    if rendered == Some(true) {
        return;
    }
    if let Some(element) = node.element_ref() {
        render_element(output, node, &element.name, &element.attrs);
    } else {
        render_children(output, node);
    }
}

fn render_raw_child(output: &mut String, node: &NodeRef<'_>) {
    let rendered = node.query(|inner| match &inner.data {
        NodeData::Text { contents } => {
            output.push_str(contents);
            true
        }
        NodeData::Comment { contents } => {
            output.push_str("<!--");
            output.push_str(contents);
            output.push_str("-->");
            true
        }
        _ => false,
    });
    if rendered != Some(true) {
        render_node(output, node);
    }
}

fn render_element(output: &mut String, node: &NodeRef<'_>, name: &QualName, attributes: &[Attr]) {
    let tag = plaintext::lower(&name.local);
    if DROPPED_SUBTREES.contains(&tag.as_str()) {
        return;
    }
    output.push('<');
    output.push_str(&tag);
    render_attributes(output, &tag, &attribute_views(name, attributes));
    output.push('>');
    if VOID_TAGS.contains(&tag.as_str()) {
        return;
    }
    let raw_text = name.ns == ns!(html) && matches!(tag.as_str(), "script" | "style");
    for child in child_nodes(node) {
        if raw_text {
            render_raw_child(output, &child);
        } else {
            render_node(output, &child);
        }
    }
    output.push_str("</");
    output.push_str(&tag);
    output.push('>');
}

fn attribute_views<'a>(name: &QualName, attributes: &'a [Attr]) -> Vec<AttributeView<'a>> {
    let mut views: Vec<AttributeView<'a>> = attributes
        .iter()
        .map(|attribute| AttributeView {
            namespace: attribute.name.prefix.as_deref().unwrap_or_default(),
            key: &attribute.name.local,
            value: &attribute.value,
        })
        .collect();
    if name.ns == ns!(html) && SORTED_ATTRIBUTE_TAGS.contains(&&*name.local) {
        views.sort_by(|left, right| {
            (left.namespace, left.key, left.value).cmp(&(right.namespace, right.key, right.value))
        });
    }
    views
}

#[derive(Default)]
struct AnchorRel<'a> {
    safe_href: bool,
    rel: Option<&'a str>,
}

fn render_attributes(output: &mut String, tag: &str, attributes: &[AttributeView<'_>]) {
    let mut anchor = AnchorRel::default();
    for attribute in attributes {
        let key = attribute.key.trim();
        if key.is_empty() {
            continue;
        }
        let normalized = plaintext::lower(key);
        let local = normalized.rsplit(':').next().unwrap_or_default();
        let namespace = attribute.namespace.trim();
        let name = if namespace.is_empty() {
            key.to_owned()
        } else {
            format!("{namespace}:{key}")
        };
        match local {
            "href" | "src" => {
                let Some(url) = safe_url(attribute.value, local) else {
                    continue;
                };
                anchor.safe_href |= tag == "a" && local == "href";
                write_attribute(output, &name, &url);
            }
            "rel" if tag == "a" => anchor.rel = Some(attribute.value),
            _ => write_attribute(output, &name, attribute.value),
        }
    }
    if tag == "a" && (anchor.safe_href || anchor.rel.is_some()) {
        let rel = anchor.rel.unwrap_or_default();
        if anchor.safe_href {
            write_attribute(output, "rel", &enforce_safe_anchor_rel(rel));
        } else {
            write_attribute(output, "rel", rel);
        }
    }
}

fn enforce_safe_anchor_rel(raw: &str) -> String {
    let mut tokens: Vec<&str> = raw.split_whitespace().collect();
    let present: Vec<String> = tokens.iter().map(|token| plaintext::lower(token)).collect();
    for required in ["noopener", "noreferrer"] {
        if !present.iter().any(|token| token == required) {
            tokens.push(required);
        }
    }
    tokens.join(" ")
}

fn write_attribute(output: &mut String, key: &str, value: &str) {
    output.push(' ');
    output.push_str(key);
    output.push_str("=\"");
    escape_html(output, value);
    output.push('"');
}

fn escape_html(output: &mut String, text: &str) {
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '\'' => output.push_str("&#39;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&#34;"),
            _ => output.push(character),
        }
    }
}
