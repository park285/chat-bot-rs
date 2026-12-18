use std::collections::HashSet;
use std::iter;
use std::sync::LazyLock;

use icu_normalizer::properties::{
    CanonicalCombiningClassMapBorrowed, CanonicalCompositionBorrowed,
    CanonicalDecompositionBorrowed, Decomposed,
};
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};

use super::unicode17;

const MAX_NON_STARTERS: usize = 30;
const GRAPHEME_JOINER: char = '\u{34f}';
const HANGUL_FIRST: u32 = 0xAC00;
const HANGUL_LAST: u32 = 0xD7A3;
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
    quick_check_yes: bool,
    combines_backward: bool,
}

const INERT: NormProps = NormProps {
    lead_ccc: 0,
    leading_non_starters: 0,
    trailing_non_starters: 0,
    quick_check_yes: true,
    combines_backward: false,
};

static COMBINES_BACKWARD: LazyLock<HashSet<char>> = LazyLock::new(combines_backward_set);

const fn is_hangul_syllable(value: char) -> bool {
    let code = value as u32;
    HANGUL_FIRST <= code && code <= HANGUL_LAST
}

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
    let expansion: Vec<char> = DecomposingNormalizerBorrowed::new_nfkd()
        .normalize_iter(iter::once(value))
        .collect();
    let non_starter =
        |candidate: &&char| ccc.get_u8(**candidate) != 0 || backward.contains(*candidate);
    let combines_backward = backward.contains(&value);
    let compatibility_stable = expansion == [value]
        || ComposingNormalizerBorrowed::new_nfkc()
            .normalize_iter(iter::once(value))
            .eq(iter::once(value));
    NormProps {
        lead_ccc: expansion.first().map_or(0, |&first| ccc.get_u8(first)),
        leading_non_starters: expansion.iter().take_while(non_starter).count(),
        trailing_non_starters: expansion.iter().rev().take_while(non_starter).count(),
        quick_check_yes: compatibility_stable && !combines_backward,
        combines_backward,
    }
}

struct StreamSafe {
    non_starters: usize,
}

impl StreamSafe {
    fn admit(&mut self, value: char) -> bool {
        let props = props(value);
        let total = self.non_starters + props.leading_non_starters;
        if total > MAX_NON_STARTERS {
            self.non_starters = props.leading_non_starters;
            return true;
        }
        self.non_starters = if props.leading_non_starters == 0 {
            props.trailing_non_starters
        } else {
            total
        };
        false
    }
}

struct ChunkWriter {
    form: Form,
    output: String,
    chunk: String,
}

impl ChunkWriter {
    fn flush(&mut self) {
        if self.chunk.is_empty() {
            return;
        }
        match self.form {
            Form::Compatibility => self
                .output
                .push_str(&ComposingNormalizerBorrowed::new_nfkc().normalize(&self.chunk)),
            Form::Canonical => self
                .output
                .push_str(&DecomposingNormalizerBorrowed::new_nfd().normalize(&self.chunk)),
        }
        self.chunk.clear();
    }
}

fn normalize(text: &str, form: Form, stream_safe: bool) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    let mut writer = ChunkWriter {
        form,
        output: String::with_capacity(text.len()),
        chunk: String::with_capacity(text.len()),
    };
    let mut stream = StreamSafe { non_starters: 0 };
    for value in text.chars() {
        if !unicode17::is_assigned(value) {
            writer.flush();
            writer.output.push(value);
            stream.non_starters = 0;
            continue;
        }
        if stream_safe && stream.admit(value) {
            writer.chunk.push(GRAPHEME_JOINER);
        }
        writer.chunk.push(value);
    }
    writer.flush();
    writer.output
}

pub(super) fn nfkc(text: &str) -> String {
    normalize(text, Form::Compatibility, true)
}

pub(super) fn nfd(text: &str) -> String {
    normalize(text, Form::Canonical, true)
}

pub(super) fn nfd_unbounded(text: &str) -> String {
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
        if !props.quick_check_yes {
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
