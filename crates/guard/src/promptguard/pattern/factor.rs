use super::node::{Flags, Node, Op};
use super::stack::{clean_alt, collapse, merge_char_class};

pub fn factor(subs: Vec<Node>) -> Vec<Node> {
    if subs.len() < 2 {
        return subs;
    }
    let subs = factor_literal_prefixes(subs);
    let subs = factor_leading_classes(subs);
    let subs = merge_class_runs(subs);
    merge_empty_runs(subs)
}

fn leading_string(node: &Node) -> (&[char], bool) {
    let node = match node.op {
        Op::Concat => node.first_sub().unwrap_or(node),
        _ => node,
    };
    if node.op == Op::Literal {
        (&node.chars, node.fold())
    } else {
        (&[], false)
    }
}

struct PrefixRun {
    prefix: Vec<char>,
    fold: bool,
    members: Vec<Node>,
}

impl PrefixRun {
    fn flush(&mut self, out: &mut Vec<Node>) {
        let mut members = std::mem::take(&mut self.members);
        if members.len() < 2 {
            out.append(&mut members);
            return;
        }
        let flags = Flags::default().set(Flags::FOLD_CASE, self.fold);
        let prefix = Node::literal(self.prefix.clone(), flags);
        let count = self.prefix.len();
        let suffixes = members
            .into_iter()
            .map(|member| remove_leading_string(member, count))
            .collect();
        let suffix = collapse(suffixes, Op::Alternate);
        out.push(Node::with_subs(Op::Concat, vec![prefix, suffix]));
    }
}

fn factor_literal_prefixes(subs: Vec<Node>) -> Vec<Node> {
    let mut out = Vec::with_capacity(subs.len());
    let mut run = PrefixRun {
        prefix: Vec::new(),
        fold: false,
        members: Vec::new(),
    };
    for sub in subs {
        let (leading, fold) = leading_string(&sub);
        let same = if fold == run.fold {
            run.prefix
                .iter()
                .zip(leading)
                .take_while(|(left, right)| left == right)
                .count()
        } else {
            0
        };
        if same > 0 {
            run.prefix.truncate(same);
        } else {
            run.flush(&mut out);
            run.prefix = leading.to_vec();
            run.fold = fold;
        }
        run.members.push(sub);
    }
    run.flush(&mut out);
    out
}

fn remove_leading_string(mut node: Node, count: usize) -> Node {
    if node.op == Op::Concat && !node.subs.is_empty() {
        let first = node.subs.remove(0);
        let first = remove_leading_string(first, count);
        if first.op != Op::EmptyMatch {
            node.subs.insert(0, first);
            return node;
        }
        return match node.subs.len() {
            0 => Node::new(Op::EmptyMatch, node.flags),
            1 => node.subs.remove(0),
            _ => node,
        };
    }
    if node.op == Op::Literal {
        node.chars.drain(..count.min(node.chars.len()));
        if node.chars.is_empty() {
            node.op = Op::EmptyMatch;
        }
    }
    node
}

fn leading_regexp(node: &Node) -> Option<&Node> {
    match node.op {
        Op::EmptyMatch => None,
        Op::Concat => node.first_sub().filter(|sub| sub.op != Op::EmptyMatch),
        _ => Some(node),
    }
}

fn factorable(first: &Node) -> bool {
    first.is_char_class()
        || (first.op == Op::Repeat
            && first.max == Some(first.min)
            && first.first_sub().is_some_and(Node::is_char_class))
}

fn remove_leading_regexp(mut node: Node) -> Node {
    if node.op == Op::Concat && !node.subs.is_empty() {
        node.subs.remove(0);
        return match node.subs.len() {
            0 => Node::new(Op::EmptyMatch, node.flags),
            1 => node.subs.remove(0),
            _ => node,
        };
    }
    Node::new(Op::EmptyMatch, Flags::default())
}

fn flush_leading(out: &mut Vec<Node>, members: &mut Vec<Node>, first: Option<&Node>) {
    let mut taken = std::mem::take(members);
    let Some(prefix) = first.filter(|_| taken.len() >= 2) else {
        out.append(&mut taken);
        return;
    };
    let prefix = prefix.clone();
    let suffixes = taken.into_iter().map(remove_leading_regexp).collect();
    let suffix = collapse(suffixes, Op::Alternate);
    out.push(Node::with_subs(Op::Concat, vec![prefix, suffix]));
}

fn factor_leading_classes(subs: Vec<Node>) -> Vec<Node> {
    let mut out = Vec::with_capacity(subs.len());
    let mut members: Vec<Node> = Vec::new();
    let mut first: Option<Node> = None;
    for sub in subs {
        let leading = leading_regexp(&sub).cloned();
        let joins = match (&first, &leading) {
            (Some(first), Some(leading)) => first.equal(leading) && factorable(first),
            _ => false,
        };
        if !joins {
            flush_leading(&mut out, &mut members, first.as_ref());
            first = leading;
        }
        members.push(sub);
    }
    flush_leading(&mut out, &mut members, first.as_ref());
    out
}

fn literal_weight(node: &Node) -> usize {
    match node.op {
        Op::Literal => node.chars.len(),
        Op::CharClass => node.class.ranges().len() * 2,
        _ => 0,
    }
}

fn flush_class_run(out: &mut Vec<Node>, run: &mut Vec<Node>) {
    if run.len() < 2 {
        out.append(run);
        return;
    }
    let mut widest = 0;
    for (index, node) in run.iter().enumerate().skip(1) {
        let current = &run[widest];
        let wider = current.op < node.op
            || (current.op == node.op && literal_weight(current) < literal_weight(node));
        if wider {
            widest = index;
        }
    }
    run.swap(0, widest);
    let mut members = std::mem::take(run).into_iter();
    let Some(mut merged) = members.next() else {
        return;
    };
    for member in members {
        merge_char_class(&mut merged, &member);
    }
    clean_alt(&mut merged);
    out.push(merged);
}

fn merge_class_runs(subs: Vec<Node>) -> Vec<Node> {
    let mut out = Vec::with_capacity(subs.len());
    let mut run = Vec::new();
    for sub in subs {
        if sub.is_char_class() {
            run.push(sub);
            continue;
        }
        flush_class_run(&mut out, &mut run);
        out.push(sub);
    }
    flush_class_run(&mut out, &mut run);
    out
}

fn merge_empty_runs(subs: Vec<Node>) -> Vec<Node> {
    let mut out: Vec<Node> = Vec::with_capacity(subs.len());
    let mut iter = subs.into_iter().peekable();
    while let Some(sub) = iter.next() {
        let duplicate =
            sub.op == Op::EmptyMatch && iter.peek().is_some_and(|next| next.op == Op::EmptyMatch);
        if !duplicate {
            out.push(sub);
        }
    }
    out
}
