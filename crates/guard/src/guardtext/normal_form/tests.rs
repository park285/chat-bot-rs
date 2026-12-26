use super::{MAX_NON_STARTERS_PER_SCALAR, props};

#[test]
fn stream_safe_limit_covers_every_unicode_scalar_expansion() {
    for value in char::MIN..=char::MAX {
        let expansion = props(value);
        let limit = MAX_NON_STARTERS_PER_SCALAR.min(value.len_utf8());
        assert!(
            expansion.leading_non_starters <= limit && expansion.trailing_non_starters <= limit,
            "{value:?}"
        );
    }
}
