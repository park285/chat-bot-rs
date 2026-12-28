use regex_syntax::hir::{Hir, HirKind};

use crate::guardtext::normalize_view;
use chatbot_platform::plaintext;

pub type LiteralGroups = Vec<Vec<String>>;

fn raw_literal_groups(hir: &Hir) -> LiteralGroups {
    match hir.kind() {
        HirKind::Literal(literal) => {
            str::from_utf8(&literal.0).map_or_default(|text| vec![vec![text.to_owned()]])
        }
        HirKind::Capture(capture) => raw_literal_groups(&capture.sub),
        HirKind::Repetition(repetition) if repetition.min > 0 => {
            raw_literal_groups(&repetition.sub)
        }
        HirKind::Concat(subs) => subs.iter().flat_map(raw_literal_groups).collect(),
        HirKind::Alternation(subs) => alternate_groups(subs),
        _ => Vec::new(),
    }
}

fn alternate_groups(subs: &[Hir]) -> LiteralGroups {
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

pub fn literal_groups(hir: &Hir) -> LiteralGroups {
    raw_literal_groups(hir)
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
                .map(|literal| normalize_view(&plaintext::lower(literal)))
                .filter(|value| !value.is_empty())
                .collect();
            values.sort_unstable();
            values.dedup();
            (!values.is_empty()).then_some(values)
        })
        .collect()
}

pub fn literal_branches(hir: &Hir) -> Vec<LiteralGroups> {
    let alternatives = match hir.kind() {
        HirKind::Capture(capture) => return literal_branches(&capture.sub),
        HirKind::Alternation(subs) => subs.as_slice(),
        _ => std::slice::from_ref(hir),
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

pub fn max_match_chars(hir: &Hir) -> Option<usize> {
    match hir.kind() {
        HirKind::Empty | HirKind::Look(_) => Some(0),
        HirKind::Literal(literal) => str::from_utf8(&literal.0)
            .ok()
            .map(|text| text.chars().count()),
        HirKind::Class(_) => Some(1),
        HirKind::Capture(capture) => max_match_chars(&capture.sub),
        HirKind::Repetition(repetition) => {
            let sub = max_match_chars(&repetition.sub);
            if sub == Some(0) {
                return sub;
            }
            sub?.checked_mul(usize::try_from(repetition.max?).ok()?)
        }
        HirKind::Concat(subs) => subs
            .iter()
            .try_fold(0, |total, sub| Some(total + max_match_chars(sub)?)),
        HirKind::Alternation(subs) => subs
            .iter()
            .try_fold(0, |widest, sub| Some(widest.max(max_match_chars(sub)?))),
    }
}
