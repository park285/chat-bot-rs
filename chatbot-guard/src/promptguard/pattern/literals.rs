use crate::guardtext::normalize_views;
use chatbot_platform::plaintext;

use super::node::{Node, Op};

pub type LiteralGroups = Vec<Vec<String>>;

fn raw_literal_groups(node: &Node) -> LiteralGroups {
    match node.op {
        Op::Literal if !node.chars.is_empty() => vec![vec![node.chars.iter().collect()]],
        Op::Capture | Op::Plus => single_sub_groups(node),
        Op::Repeat if node.min > 0 => single_sub_groups(node),
        Op::Concat => node.subs.iter().flat_map(raw_literal_groups).collect(),
        Op::Alternate => alternate_groups(&node.subs),
        _ => Vec::new(),
    }
}

fn single_sub_groups(node: &Node) -> LiteralGroups {
    match node.subs.as_slice() {
        [sub] => raw_literal_groups(sub),
        _ => Vec::new(),
    }
}

fn alternate_groups(subs: &[Node]) -> LiteralGroups {
    let mut combined = Vec::new();
    for sub in subs {
        let candidate = best_literal_group(&raw_literal_groups(sub));
        if candidate.is_empty() {
            return Vec::new();
        }
        combined.extend(candidate);
    }
    vec![combined]
}

pub fn best_literal_group(groups: &[Vec<String>]) -> Vec<String> {
    let mut best: &[String] = &[];
    let mut best_length = 0;
    for group in groups {
        let minimum = minimum_literal_chars(group);
        if minimum > best_length {
            best = group;
            best_length = minimum;
        }
    }
    best.to_vec()
}

pub fn minimum_literal_chars(values: &[String]) -> usize {
    values
        .iter()
        .map(|value| value.chars().count())
        .min()
        .unwrap_or(0)
}

pub fn literal_groups(node: &Node) -> LiteralGroups {
    raw_literal_groups(node)
        .into_iter()
        .map(|group| {
            let mut group: Vec<String> =
                group.iter().map(|value| plaintext::lower(value)).collect();
            group.sort_unstable();
            group.dedup();
            group
        })
        .collect()
}

pub fn normalize_literal_groups(groups: &[Vec<String>]) -> LiteralGroups {
    groups
        .iter()
        .filter_map(|group| {
            let mut values: Vec<String> = group
                .iter()
                .map(|literal| normalize_views(&plaintext::lower(literal)).norm)
                .filter(|value| !value.is_empty())
                .collect();
            values.sort_unstable();
            values.dedup();
            (!values.is_empty()).then_some(values)
        })
        .collect()
}

pub fn literal_branches(node: &Node) -> Vec<LiteralGroups> {
    if node.op == Op::Capture
        && let [sub] = node.subs.as_slice()
    {
        return literal_branches(sub);
    }
    let alternatives = if node.op == Op::Alternate {
        node.subs.as_slice()
    } else {
        std::slice::from_ref(node)
    };
    let mut branches = Vec::with_capacity(alternatives.len());
    for alternative in alternatives {
        let groups = normalize_literal_groups(&raw_literal_groups(alternative));
        if groups.is_empty() {
            return Vec::new();
        }
        branches.push(groups);
    }
    branches
}

pub fn max_match_chars(node: &Node) -> Option<usize> {
    match node.op {
        Op::Literal => Some(node.chars.len()),
        Op::CharClass | Op::AnyChar | Op::AnyCharNotNl => Some(1),
        Op::Capture | Op::Quest => node.first_sub().map_or(Some(0), max_match_chars),
        Op::Star | Op::Plus => unbounded_repeat_chars(node),
        Op::Repeat => bounded_repeat_chars(node),
        Op::Concat => node
            .subs
            .iter()
            .try_fold(0, |total, sub| Some(total + max_match_chars(sub)?)),
        Op::Alternate => node
            .subs
            .iter()
            .try_fold(0, |widest, sub| Some(widest.max(max_match_chars(sub)?))),
        Op::NoMatch
        | Op::EmptyMatch
        | Op::BeginLine
        | Op::EndLine
        | Op::BeginText
        | Op::EndText
        | Op::WordBoundary
        | Op::NoWordBoundary => Some(0),
        Op::LeftParen | Op::VerticalBar => None,
    }
}

fn unbounded_repeat_chars(node: &Node) -> Option<usize> {
    match node.first_sub().map(max_match_chars) {
        Some(Some(0)) => Some(0),
        _ => None,
    }
}

fn bounded_repeat_chars(node: &Node) -> Option<usize> {
    let sub = node.first_sub().map_or(Some(0), max_match_chars);
    if sub == Some(0) {
        return Some(0);
    }
    let max = usize::try_from(node.max?).ok()?;
    sub?.checked_mul(max)
}
