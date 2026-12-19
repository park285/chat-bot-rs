use super::{normal_form, unicode17};

pub(super) fn unicode17_nfd(value: &str) -> String {
    if value
        .chars()
        .any(|current| !current.is_ascii() && unicode17::in_nfd_delta(current))
    {
        normal_form::nfd_unbounded(value)
    } else {
        normal_form::nfd(value)
    }
}

pub(super) fn skeleton(value: &str) -> String {
    let decomposed = unicode17_nfd(value);
    let mut mapped = String::with_capacity(decomposed.len());
    for current in decomposed.chars() {
        match unicode17::confusable(current) {
            Some(replacement) => mapped.push_str(replacement),
            None => mapped.push(current),
        }
    }
    unicode17_nfd(&mapped)
}
