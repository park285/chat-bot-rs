use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use proc_macro2::{Span, TokenStream, TokenTree};
use syn::ext::IdentExt;
use syn::visit::{self, Visit};
use syn::{Attribute, Ident, ItemMod, ItemUse, UseTree};

type Graph = BTreeMap<String, BTreeSet<String>>;

#[derive(Debug)]
struct Edge {
    location: String,
    source: String,
    destination: String,
}

fn layer(parts: &[String]) -> String {
    match parts {
        [root, child, ..] if root == "bot" => format!("{root}::{child}"),
        [root, ..] => root.clone(),
        _ => String::new(),
    }
}

fn forbidden(from: &str, to: &str) -> bool {
    matches!(
        (from, root(to)),
        ("admin" | "storage" | "platform", "bot" | "app" | "runtime")
            | (
                "platform",
                "ai" | "inbox" | "storage" | "config" | "admin" | "session"
            )
    )
}

fn is_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("test")
            || (attr.path().is_ident("cfg")
                && attr.parse_args::<Ident>().is_ok_and(|arg| arg == "test"))
    })
}

#[derive(Default)]
struct References {
    file: PathBuf,
    scope: Vec<String>,
    edges: Vec<Edge>,
}

impl References {
    fn inspect(&mut self, source: &str) {
        let syntax = syn::parse_file(source)
            .unwrap_or_else(|error| panic!("{}: {error}", self.file.display()));
        self.visit_file(&syntax);
    }

    fn record(&mut self, span: Span, names: &[String]) {
        let [first, rest @ ..] = names else {
            return;
        };
        let mut path = match first.as_str() {
            "crate" => Vec::new(),
            "self" => self.scope.clone(),
            "super" => self.scope[..self.scope.len().saturating_sub(1)].to_vec(),
            _ => return,
        };
        for name in rest {
            match name.as_str() {
                "self" => {}
                "super" => {
                    path.pop();
                }
                _ => path.push(name.clone()),
            }
        }
        let source = layer(&self.scope);
        let destination = layer(&path);
        if !source.is_empty() && !destination.is_empty() && source != destination {
            self.edges.push(Edge {
                location: format!("{}:{}", self.file.display(), span.start().line),
                source,
                destination,
            });
        }
    }

    fn imports(&mut self, mut path: Vec<String>, tree: &UseTree) {
        match tree {
            UseTree::Path(prefix) => {
                path.push(prefix.ident.unraw().to_string());
                self.imports(path, &prefix.tree);
            }
            UseTree::Group(group) => {
                for item in &group.items {
                    self.imports(path.clone(), item);
                }
            }
            UseTree::Name(item) => {
                path.push(item.ident.unraw().to_string());
                self.record(item.ident.span(), &path);
            }
            UseTree::Rename(item) => {
                path.push(item.ident.unraw().to_string());
                self.record(item.ident.span(), &path);
            }
            UseTree::Glob(item) => self.record(item.star_token.span, &path),
        }
    }

    fn macro_path(&mut self, name: &Ident, tokens: &[TokenTree]) -> usize {
        let mut path = vec![name.to_string()];
        let mut consumed = 0;
        while let [
            TokenTree::Punct(left),
            TokenTree::Punct(right),
            TokenTree::Ident(next),
            ..,
        ] = &tokens[consumed..]
        {
            if left.as_char() != ':' || right.as_char() != ':' {
                break;
            }
            path.push(next.unraw().to_string());
            consumed += 3;
        }
        if let [
            TokenTree::Punct(left),
            TokenTree::Punct(right),
            group @ TokenTree::Group(_),
            ..,
        ] = &tokens[consumed..]
            && left.as_char() == ':'
            && right.as_char() == ':'
            && let Ok(tree) = syn::parse2::<UseTree>(TokenStream::from(group.clone()))
        {
            self.imports(path.clone(), &tree);
        }
        self.record(name.span(), &path);
        consumed
    }

    fn macro_tokens(&mut self, stream: TokenStream) {
        let tokens: Vec<_> = stream.into_iter().collect();
        let mut index = 0;
        while let Some(first) = tokens.get(index) {
            index += 1;
            match first {
                TokenTree::Group(group) => self.macro_tokens(group.stream()),
                TokenTree::Ident(name)
                    if matches!(name.to_string().as_str(), "crate" | "super" | "self") =>
                {
                    index += self.macro_path(name, &tokens[index..]);
                }
                _ => {}
            }
        }
    }
}

impl<'ast> Visit<'ast> for References {
    fn visit_item_use(&mut self, item: &'ast ItemUse) {
        if !is_test(&item.attrs) {
            self.imports(Vec::new(), &item.tree);
        }
    }
    fn visit_item_mod(&mut self, module: &'ast ItemMod) {
        if is_test(&module.attrs) {
            return;
        }
        self.scope.push(module.ident.unraw().to_string());
        visit::visit_item_mod(self, module);
        self.scope.pop();
    }
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if !is_test(&item.attrs) {
            visit::visit_item_fn(self, item);
        }
    }
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if !is_test(&item.attrs) {
            visit::visit_item_impl(self, item);
        }
    }
    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if !is_test(&item.attrs) {
            visit::visit_impl_item_fn(self, item);
        }
    }
    fn visit_path(&mut self, path: &'ast syn::Path) {
        if let Some(first) = path.segments.first() {
            let names: Vec<_> = path
                .segments
                .iter()
                .map(|part| part.ident.unraw().to_string())
                .collect();
            self.record(first.ident.span(), &names);
        }
        visit::visit_path(self, path);
    }
    fn visit_macro(&mut self, call: &'ast syn::Macro) {
        self.visit_path(&call.path);
        self.macro_tokens(call.tokens.clone());
    }
}

fn collect(root: &Path, dir: &Path, edges: &mut Vec<Edge>) {
    for entry in fs::read_dir(dir).expect("read Rust sources") {
        let entry = entry.expect("source entry");
        let path = entry.path();
        let name = entry.file_name();
        if matches!(
            name.to_str(),
            Some("tests" | "tests.rs" | "bin" | "main.rs" | "lib.rs")
        ) {
            continue;
        }
        let kind = entry.file_type().expect("file type");
        if kind.is_dir() {
            collect(root, &path, edges);
        }
        if !kind.is_file() || path.extension().is_none_or(|ext| ext != "rs") {
            continue;
        }
        let file = path.strip_prefix(root).expect("relative path").to_owned();
        let mut scope: Vec<String> = file
            .with_extension("")
            .iter()
            .map(|s| s.to_str().expect("module name").to_owned())
            .collect();
        if scope.last().is_some_and(|part| part == "mod") {
            scope.pop();
        }
        let mut refs = References {
            file,
            scope,
            ..References::default()
        };
        refs.inspect(&fs::read_to_string(&path).expect("read source"));
        edges.extend(refs.edges);
    }
}

fn reaches<'a>(graph: &'a Graph, source: &'a str, destination: &str) -> bool {
    let mut seen = BTreeSet::new();
    let mut queue = vec![source];
    while let Some(node) = queue.pop() {
        if node == destination {
            return true;
        }
        if seen.insert(node)
            && let Some(targets) = graph.get(node)
        {
            queue.extend(targets.iter().map(String::as_str));
        }
    }
    false
}

fn root(name: &str) -> &str {
    name.split("::").next().unwrap_or_default()
}

fn cycles(edges: &[Edge], granular: bool) -> Vec<String> {
    let mut graph = Graph::new();
    for edge in edges {
        let (from, to) = if granular {
            (&*edge.source, &*edge.destination)
        } else {
            (root(&edge.source), root(&edge.destination))
        };
        if from != to {
            graph.entry(from.into()).or_default().insert(to.into());
        }
    }
    let mut failures = Vec::new();
    for (from, targets) in &graph {
        for to in targets {
            if reaches(&graph, to, from) {
                failures.push(format!("{from} -> {to}"));
            }
        }
    }
    failures
}

#[test]
fn library_dependencies_respect_boundaries_and_are_acyclic() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut edges = Vec::new();
    collect(&root, &root, &mut edges);
    assert!(
        edges
            .iter()
            .any(|edge| edge.source == "bot::service" && edge.destination == "bot::answer")
    );
    let mut failures = BTreeSet::new();
    for edge in &edges {
        if forbidden(&edge.source, &edge.destination) {
            failures.insert(format!(
                "{} {} -> {}",
                edge.location, edge.source, edge.destination
            ));
        }
    }
    for granular in [false, true] {
        failures.extend(cycles(&edges, granular));
    }
    assert_eq!(failures, BTreeSet::new());
}

type PathCase = (&'static str, &'static str, bool);
const PATH_CASES: &[PathCase] = &[
    ("admin", "use super::bot::types::*;", true),
    ("admin::handler", "use super::runtime::State;", false),
    (
        "admin::handler",
        "use super::super::{runtime as bridge};",
        true,
    ),
    (
        "storage",
        "use crate::{platform::{ai,app}, {bot::reply as r}};",
        true,
    ),
    (
        "storage",
        "use crate::platform::{self, app::runtime};",
        false,
    ),
    ("storage", "mod local { use super::runtime::State; }", false),
    ("storage", "mod local { use super::super::app; }", true),
    (
        "storage",
        "#[cfg(test)] mod local { use crate::app; }",
        false,
    ),
    (
        "platform",
        "pub use crate::{platform::{self,storage}, {session as s}};",
        true,
    ),
    (
        "platform::observability",
        "fn x(){self::inbox::start();tokio::runtime::start();}",
        false,
    ),
    (
        "platform",
        "macro_rules! x { () => { $crate::bot::emit!() } }",
        true,
    ),
    (
        "platform",
        "trace!(wrap!(crate::storage::snapshot()));",
        true,
    ),
    (
        "platform",
        "generate! { use crate::{storage::A, platform::B}; }",
        true,
    ),
    (
        "platform",
        "log!(\"crate::bot::emit\", r\"super::admin\");",
        false,
    ),
    ("platform", "type A = Option<crate::r#ai::Model>;", true),
    ("platform", "use self::metrics::admin;", false),
    ("bot::service", "use crate::bot::answer::Controller;", false),
    (
        "admin",
        "fn query() -> crate::session::Session { todo!() }",
        false,
    ),
];

#[test]
fn module_resolution_distinguishes_nested_groups_inline_modules_and_macro_paths() {
    for &(scope, source, expected) in PATH_CASES {
        let mut refs = References {
            scope: scope.split("::").map(str::to_owned).collect(),
            ..References::default()
        };
        refs.inspect(source);
        assert_eq!(
            refs.edges
                .iter()
                .any(|e| forbidden(&e.source, &e.destination)),
            expected,
            "{scope} {source}"
        );
    }
}

#[test]
fn transitive_cycles_are_visible_at_both_module_depths() {
    let mut edges = Vec::new();
    for (from, to) in [
        ("bot::service", "bot::draw"),
        ("bot::draw", "storage"),
        ("storage", "bot::service"),
    ] {
        edges.push(Edge {
            source: from.into(),
            destination: to.into(),
            location: String::new(),
        });
    }
    assert_eq!(cycles(&edges, false).len(), 2);
    assert_eq!(cycles(&edges, true).len(), 3);
}
