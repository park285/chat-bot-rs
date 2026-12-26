use std::borrow::Cow;

use super::{normal_form, unicode17};

pub(super) fn unicode17_nfd(value: &str) -> Cow<'_, str> {
    if normal_form::stream_safe_by_length(value)
        || value
            .chars()
            .any(|current| !current.is_ascii() && unicode17::in_nfd_delta(current))
    {
        normal_form::nfd_unbounded(value)
    } else {
        normal_form::nfd(value)
    }
}

pub(super) fn skeleton(value: &str) -> Cow<'_, str> {
    let decomposed = unicode17_nfd(value);
    let mut mapped = String::new();
    let mut start = 0;
    for (index, current) in decomposed.char_indices() {
        if let Some(replacement) = unicode17::confusable(current) {
            if start == 0 {
                mapped.reserve(decomposed.len());
            }
            mapped.push_str(&decomposed[start..index]);
            mapped.push_str(replacement);
            start = index + current.len_utf8();
        }
    }
    if start == 0 {
        match decomposed {
            Cow::Borrowed(_) => return decomposed,
            Cow::Owned(ref text) if normal_form::stream_safe_by_length(text) => return decomposed,
            Cow::Owned(text) => mapped = text,
        }
    } else {
        mapped.push_str(&decomposed[start..]);
    }
    match unicode17_nfd(&mapped) {
        Cow::Borrowed(_) => Cow::Owned(mapped),
        Cow::Owned(normalized) => Cow::Owned(normalized),
    }
}
