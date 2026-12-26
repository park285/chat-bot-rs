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

fn collect_lib_reexports(root: &Path) -> BTreeMap<String, Vec<String>> {
    let lib_path = root.join("lib.rs");
    let Ok(source) = fs::read_to_string(&lib_path) else {
        return BTreeMap::new();
    };
    let syntax =
        syn::parse_file(&source).unwrap_or_else(|error| panic!("{}: {error}", lib_path.display()));
    let mut exports = BTreeMap::new();
    for item in &syntax.items {
        if let syn::Item::Use(use_item) = item
            && !is_test(&use_item.attrs)
            && !matches!(use_item.vis, syn::Visibility::Inherited)
        {
            record_reexport(&use_item.tree, Vec::new(), &mut exports);
        }
    }
    exports
}

fn record_reexport(
    tree: &UseTree,
    mut prefix: Vec<String>,
    exports: &mut BTreeMap<String, Vec<String>>,
) {
    match tree {
        UseTree::Path(path) => {
            let ident = path.ident.unraw().to_string();
            if ident != "self" && ident != "crate" {
                prefix.push(ident);
            }
            record_reexport(&path.tree, prefix, exports);
        }
        UseTree::Group(group) => {
            for item in &group.items {
                record_reexport(item, prefix.clone(), exports);
            }
        }
        UseTree::Name(name) if !prefix.is_empty() => {
            exports.insert(name.ident.unraw().to_string(), prefix);
        }
        UseTree::Rename(rename) if !prefix.is_empty() => {
            exports.insert(rename.rename.unraw().to_string(), prefix);
        }
        UseTree::Name(_) | UseTree::Rename(_) | UseTree::Glob(_) => {}
    }
}

fn is_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("test")
            || (attr.path().is_ident("cfg")
                && attr.parse_args::<Ident>().is_ok_and(|arg| arg == "test"))
    })
}

#[derive(Default)]
struct References<'a> {
    file: PathBuf,
    scope: Vec<String>,
    exports: Option<&'a BTreeMap<String, Vec<String>>>,
    edges: Vec<Edge>,
}

impl References<'_> {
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
        if first == "crate"
            && let Some(first_seg) = path.first()
            && let Some(target_prefix) = self.exports.and_then(|map| map.get(first_seg))
        {
            let mut resolved = target_prefix.clone();
            resolved.extend(path);
            path = resolved;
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

impl<'ast> Visit<'ast> for References<'_> {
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

fn collect(
    root: &Path,
    dir: &Path,
    exports: &BTreeMap<String, Vec<String>>,
    edges: &mut Vec<Edge>,
) {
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
            collect(root, &path, exports, edges);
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
            exports: Some(exports),
            edges: Vec::new(),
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
    let mut graph: Graph = BTreeMap::new();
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

#[test]
fn library_dependencies_are_acyclic() {
    let chatbot = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let crates = fs::read_dir(chatbot.join("../crates"))
        .expect("read workspace crates")
        .map(|entry| entry.expect("crate entry").path())
        .filter(|path| path.join("Cargo.toml").is_file());
    let mut failures = BTreeSet::new();
    for library in std::iter::once(chatbot).chain(crates) {
        let root = library.join("src");
        let exports = collect_lib_reexports(&root);
        let mut edges = Vec::new();
        collect(&root, &root, &exports, &mut edges);
        for cycle in cycles(&edges) {
            failures.insert(format!("{}: {cycle}", library.display()));
        }
    }
    assert_eq!(failures, BTreeSet::new());
}
