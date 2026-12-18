use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use proc_macro2::{TokenStream, TokenTree};
use syn::ext::IdentExt;
use syn::visit::{self, Visit};
use syn::{Attribute, Ident, ItemMod, ItemUse, UseTree};

type Graph = BTreeMap<String, BTreeSet<String>>;

#[derive(Debug)]
struct Edge {
    source: String,
    destination: String,
}

fn layer(parts: &[String]) -> String {
    parts.first().cloned().unwrap_or_default()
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

    fn record(&mut self, names: &[String]) {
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
                self.record(&path);
            }
            UseTree::Rename(item) => {
                path.push(item.ident.unraw().to_string());
                self.record(&path);
            }
            UseTree::Glob(_) => self.record(&path),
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
        self.record(&path);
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
        let names: Vec<_> = path
            .segments
            .iter()
            .map(|part| part.ident.unraw().to_string())
            .collect();
        self.record(&names);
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

fn cycles(edges: &[Edge]) -> Vec<String> {
    let mut graph = Graph::new();
    for edge in edges {
        graph
            .entry(edge.source.clone())
            .or_default()
            .insert(edge.destination.clone());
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

type Library = (&'static str, &'static str, &'static str);
const LIBRARIES: &[Library] = &[
    ("chatbot", "runtime", "app"),
    ("chatbot-admin", "handler", "paging"),
    ("chatbot-claude", "echo", "request"),
    ("chatbot-commands", "image", "answer"),
    ("chatbot-draw", "controller", "state"),
    ("chatbot-emoticon", "store", "cache"),
    ("chatbot-features", "irisreply", "artifact"),
    ("chatbot-guard", "promptguard", "guardtext"),
    ("chatbot-inbox", "consume", "item"),
    ("chatbot-market", "adapter", "stock"),
    ("chatbot-media", "longtext", "json"),
    ("chatbot-mentioninbox", "admission", "delivery"),
    ("chatbot-observability", "attempts", "analytics"),
    ("chatbot-openaicompat", "exchange", "wire"),
    ("chatbot-platform", "irisrequest", "digest"),
    ("chatbot-provider", "websearch", "ai"),
    ("chatbot-quota", "draws", "ledger"),
    ("chatbot-service", "commands", "reply"),
    ("chatbot-session", "prompt", "messages"),
    ("chatbot-state", "testsupport", "storage"),
    ("chatbot-valkey", "bootstrap", "target"),
    ("chatbot-vertexai", "image", "request"),
];

#[test]
fn library_dependencies_are_acyclic() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut failures = BTreeSet::new();
    for &(library, source, destination) in LIBRARIES {
        let root = workspace.join(library).join("src");
        let mut edges = Vec::new();
        collect(&root, &root, &mut edges);
        assert!(
            edges
                .iter()
                .any(|edge| edge.source == source && edge.destination == destination),
            "{library}: {source} -> {destination}"
        );
        failures.extend(
            cycles(&edges)
                .into_iter()
                .map(|cycle| format!("{library}: {cycle}")),
        );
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
        "admin",
        "use crate::{platform::{ai,app}, {bot::reply as r}};",
        true,
    ),
    ("admin", "use crate::platform::{self, app::runtime};", false),
    ("admin", "mod local { use super::runtime::State; }", false),
    ("admin", "mod local { use super::super::app; }", true),
    ("admin", "#[cfg(test)] mod local { use crate::app; }", false),
    (
        "admin",
        "pub use crate::{storage::{self,admin}, {runtime as s}};",
        true,
    ),
    (
        "admin::audit",
        "fn x(){self::bot::start();tokio::runtime::start();}",
        false,
    ),
    (
        "admin",
        "macro_rules! x { () => { $crate::bot::emit!() } }",
        true,
    ),
    ("admin", "trace!(wrap!(crate::app::snapshot()));", true),
    (
        "admin",
        "generate! { use crate::{runtime::A, storage::B}; }",
        true,
    ),
    (
        "admin",
        "log!(\"crate::bot::emit\", r\"super::admin\");",
        false,
    ),
    ("admin", "type A = Option<crate::r#bot::Model>;", true),
    ("admin", "use self::metrics::bot;", false),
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
                .any(|e| matches!(&*e.destination, "bot" | "app" | "runtime")),
            expected,
            "{scope} {source}"
        );
    }
}

#[test]
fn transitive_cycles_are_visible() {
    let mut edges = Vec::new();
    for (from, to) in [
        ("service", "draw"),
        ("draw", "storage"),
        ("storage", "service"),
    ] {
        edges.push(Edge {
            source: from.into(),
            destination: to.into(),
        });
    }
    assert_eq!(cycles(&edges).len(), 3);
}
