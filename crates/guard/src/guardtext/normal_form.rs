use std::borrow::Cow;
use std::collections::HashSet;
use std::iter;
use std::sync::LazyLock;

use icu_normalizer::properties::{
    CanonicalCombiningClassMapBorrowed, CanonicalCompositionBorrowed,
    CanonicalDecompositionBorrowed, Decomposed,
};
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};

use super::unicode17::{self, is_hangul_syllable};

#[cfg(test)]
mod tests;

const MAX_NON_STARTERS: usize = 30;
const MAX_NON_STARTERS_PER_SCALAR: usize = 3;
const GRAPHEME_JOINER: char = '\u{34f}';
const HANGUL_FIRST: u32 = 0xAC00;
const HANGUL_TRAILING_COUNT: u32 = 28;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Compatibility,
    Canonical,
}

#[derive(Clone, Copy)]
struct NormProps {
    lead_ccc: u8,
    leading_non_starters: usize,
    trailing_non_starters: usize,
    unchanged: bool,
    combines_backward: bool,
}

const INERT: NormProps = NormProps {
    lead_ccc: 0,
    leading_non_starters: 0,
    trailing_non_starters: 0,
    unchanged: true,
    combines_backward: false,
};

static COMBINES_BACKWARD: LazyLock<HashSet<char>> = LazyLock::new(combines_backward_set);

fn primary_pair(value: char) -> Option<(char, char)> {
    if is_hangul_syllable(value) {
        return None;
    }
    match CanonicalDecompositionBorrowed::new().decompose(value) {
        Decomposed::Expansion(first, second)
            if CanonicalCompositionBorrowed::new().compose(first, second) == Some(value) =>
        {
            Some((first, second))
        }
        _ => None,
    }
}

fn is_one_way(value: char) -> bool {
    !is_hangul_syllable(value)
        && CanonicalDecompositionBorrowed::new().decompose(value) != Decomposed::Default
        && primary_pair(value).is_none()
}

fn combines_backward_set() -> HashSet<char> {
    let mut set: HashSet<char> = ('\u{1161}'..='\u{1175}')
        .chain('\u{11a8}'..='\u{11c2}')
        .collect();
    let composites: Vec<(char, char, char)> = (0..=u32::from(char::MAX))
        .filter_map(char::from_u32)
        .filter(|&value| unicode17::is_assigned(value))
        .filter_map(|value| primary_pair(value).map(|(first, second)| (value, first, second)))
        .collect();
    for &(_, _, second) in &composites {
        if !is_one_way(second) {
            set.insert(second);
        }
    }
    for &(composite, first, _) in &composites {
        if set.contains(&first) {
            set.insert(composite);
        }
    }
    set
}

fn props(value: char) -> NormProps {
    if value.is_ascii() || !unicode17::is_assigned(value) {
        return INERT;
    }
    assigned_props(value)
}

fn assigned_props(value: char) -> NormProps {
    if is_hangul_syllable(value) {
        let trailing = if (u32::from(value) - HANGUL_FIRST).is_multiple_of(HANGUL_TRAILING_COUNT) {
            1
        } else {
            2
        };
        return NormProps {
            trailing_non_starters: trailing,
            ..INERT
        };
    }
    decomposed_props(value)
}

fn decomposed_props(value: char) -> NormProps {
    let ccc = CanonicalCombiningClassMapBorrowed::new();
    let backward = &*COMBINES_BACKWARD;
    let expansion = DecomposingNormalizerBorrowed::new_nfkd().normalize_iter(iter::once(value));
    let mut props = INERT;
    for (index, part) in expansion.enumerate() {
        let class = ccc.get_u8(part);
        if index == 0 {
            props.lead_ccc = class;
        }
        props.unchanged = index == 0 && part == value;
        if class == 0 && !backward.contains(&part) {
            props.trailing_non_starters = 0;
        } else {
            if props.leading_non_starters == index {
                props.leading_non_starters += 1;
            }
            props.trailing_non_starters += 1;
        }
    }
    props.combines_backward = backward.contains(&value);
    props
}

#[derive(Default)]
struct StreamSafe {
    non_starters: usize,
    pending: usize,
}

impl StreamSafe {
    fn admit(&mut self, prefix: &str, value: char) -> bool {
        if self.non_starters + (self.pending + 1) * MAX_NON_STARTERS_PER_SCALAR <= MAX_NON_STARTERS
        {
            self.pending += 1;
            return false;
        }
        let pending = std::mem::take(&mut self.pending);
        let props = assigned_props(value);
        if props.leading_non_starters == 0 {
            self.non_starters = props.trailing_non_starters;
            return false;
        }
        let mut total = props.leading_non_starters;
        for previous in prefix.chars().rev().take(pending) {
            let prior = assigned_props(previous);
            if prior.leading_non_starters == 0 {
                self.non_starters = prior.trailing_non_starters;
                break;
            }
            total += prior.leading_non_starters;
        }
        total += self.non_starters;
        if total > MAX_NON_STARTERS {
            self.non_starters = props.leading_non_starters;
            return true;
        }
        self.non_starters = total;
        false
    }
}

impl Form {
    fn normalize(self, text: &str) -> Cow<'_, str> {
        match self {
            Self::Compatibility => ComposingNormalizerBorrowed::new_nfkc().normalize(text),
            Self::Canonical => DecomposingNormalizerBorrowed::new_nfd().normalize(text),
        }
    }
}

fn normalize(text: &str, form: Form, stream_safe: bool) -> Cow<'_, str> {
    if text.is_ascii() {
        return Cow::Borrowed(text);
    }
    let mut output = String::new();
    let mut start = 0;
    let mut stream = StreamSafe::default();
    for (index, value) in text.char_indices() {
        if value.is_ascii() {
            stream = StreamSafe::default();
            continue;
        }
        let assigned = unicode17::is_assigned(value);
        if assigned && (!stream_safe || !stream.admit(&text[..index], value)) {
            continue;
        }
        if start == 0 {
            output.reserve(text.len());
        }
        output.push_str(&form.normalize(&text[start..index]));
        if assigned {
            output.push(GRAPHEME_JOINER);
            start = index;
        } else {
            output.push(value);
            start = index + value.len_utf8();
            stream = StreamSafe::default();
        }
    }
    let tail = form.normalize(&text[start..]);
    if start == 0 {
        return tail;
    }
    output.push_str(&tail);
    Cow::Owned(output)
}

pub(super) const fn stream_safe_by_length(text: &str) -> bool {
    text.len() <= MAX_NON_STARTERS
}

pub(super) fn nfkc(text: &str) -> Cow<'_, str> {
    normalize(text, Form::Compatibility, !stream_safe_by_length(text))
}

pub(super) fn nfd(text: &str) -> Cow<'_, str> {
    normalize(text, Form::Canonical, true)
}

pub(super) fn nfd_unbounded(text: &str) -> Cow<'_, str> {
    normalize(text, Form::Canonical, false)
}

pub(super) fn nfkc_quick_check(text: &str) -> bool {
    let mut last_ccc = 0_u8;
    let mut non_starters = 0_usize;
    for value in text.chars() {
        if value.is_ascii() {
            last_ccc = 0;
            non_starters = 0;
            continue;
        }
        let props = props(value);
        let total = non_starters + props.leading_non_starters;
        if total > MAX_NON_STARTERS {
            return false;
        }
        if props.leading_non_starters == 0 {
            non_starters = props.trailing_non_starters;
        } else {
            non_starters = total;
            if last_ccc > props.lead_ccc {
                return false;
            }
        }
        if props.combines_backward
            || (!props.unchanged
                && ComposingNormalizerBorrowed::new_nfkc()
                    .normalize_iter(iter::once(value))
                    .ne(iter::once(value)))
        {
            return false;
        }
        last_ccc = props.lead_ccc;
    }
    true
}

pub(super) fn nfkc_boundary_before(text: &str) -> bool {
    text.chars().next().is_none_or(|first| {
        let props = props(first);
        props.lead_ccc == 0 && !props.combines_backward
    })
}
