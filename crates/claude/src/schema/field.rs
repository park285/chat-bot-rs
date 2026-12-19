#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Str,
    Bool,
    Uint,
    Number,
    Any,
    AnyList,
    StrList,
    Sub,
    SubList,
    SubMap,
    Ordered,
    StrListMap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Field {
    pub index: usize,
    pub name: &'static str,
    pub kind: Kind,
    pub supported: bool,
}

#[derive(Clone, Copy)]
struct Spec {
    name: &'static str,
    kind: Kind,
    supported: bool,
}

const fn spec(name: &'static str, kind: Kind, supported: bool) -> Spec {
    Spec {
        name,
        kind,
        supported,
    }
}

const TABLE: [Spec; 53] = [
    spec("$schema", Kind::Str, false),
    spec("$id", Kind::Str, false),
    spec("$anchor", Kind::Str, false),
    spec("$ref", Kind::Str, true),
    spec("$dynamicRef", Kind::Str, false),
    spec("$defs", Kind::SubMap, true),
    spec("$comment", Kind::Str, false),
    spec("allOf", Kind::SubList, true),
    spec("anyOf", Kind::SubList, true),
    spec("oneOf", Kind::SubList, true),
    spec("not", Kind::Sub, false),
    spec("if", Kind::Sub, false),
    spec("then", Kind::Sub, false),
    spec("else", Kind::Sub, false),
    spec("dependentSchemas", Kind::SubMap, false),
    spec("prefixItems", Kind::SubList, false),
    spec("items", Kind::Sub, true),
    spec("contains", Kind::Sub, false),
    spec("properties", Kind::Ordered, true),
    spec("patternProperties", Kind::SubMap, false),
    spec("additionalProperties", Kind::Sub, true),
    spec("propertyNames", Kind::Sub, false),
    spec("type", Kind::Str, true),
    spec("enum", Kind::AnyList, true),
    spec("const", Kind::Any, true),
    spec("multipleOf", Kind::Number, false),
    spec("maximum", Kind::Number, false),
    spec("exclusiveMaximum", Kind::Number, false),
    spec("minimum", Kind::Number, false),
    spec("exclusiveMinimum", Kind::Number, false),
    spec("maxLength", Kind::Uint, false),
    spec("minLength", Kind::Uint, false),
    spec("pattern", Kind::Str, true),
    spec("maxItems", Kind::Uint, false),
    spec("minItems", Kind::Uint, true),
    spec("uniqueItems", Kind::Bool, false),
    spec("maxContains", Kind::Uint, false),
    spec("minContains", Kind::Uint, false),
    spec("maxProperties", Kind::Uint, false),
    spec("minProperties", Kind::Uint, false),
    spec("required", Kind::StrList, true),
    spec("dependentRequired", Kind::StrListMap, false),
    spec("format", Kind::Str, true),
    spec("contentEncoding", Kind::Str, false),
    spec("contentMediaType", Kind::Str, false),
    spec("contentSchema", Kind::Sub, false),
    spec("title", Kind::Str, true),
    spec("description", Kind::Str, true),
    spec("default", Kind::Any, false),
    spec("deprecated", Kind::Bool, false),
    spec("readOnly", Kind::Bool, false),
    spec("writeOnly", Kind::Bool, false),
    spec("examples", Kind::AnyList, false),
];

pub fn named(name: &str) -> Field {
    field(name).expect("known schema field")
}

pub fn lookup(key: &str) -> Option<Field> {
    field(key).or_else(|| {
        TABLE
            .iter()
            .position(|spec| spec.name.eq_ignore_ascii_case(key))
            .map(at)
    })
}

fn field(name: &str) -> Option<Field> {
    TABLE.iter().position(|spec| spec.name == name).map(at)
}

const fn at(index: usize) -> Field {
    let spec = TABLE[index];
    Field {
        index,
        name: spec.name,
        kind: spec.kind,
        supported: spec.supported,
    }
}
