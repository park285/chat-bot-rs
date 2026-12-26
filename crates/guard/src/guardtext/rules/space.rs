use std::borrow::Cow;

use super::super::base64::{decode_readable, is_base64_char, token_end};
use super::super::decode::MIN_BASE64_CANDIDATE_LEN;

pub(super) const MIN_SPLIT_PART_LEN: usize = 4;

pub fn normalize_single_space_base64(input: &str) -> Cow<'_, str> {
    if input.len() <= MIN_BASE64_CANDIDATE_LEN {
        return Cow::Borrowed(input);
    }
    let mut normalized = String::new();
    let mut last_write = 0;
    for (index, _) in input.match_indices(' ') {
        if index >= MIN_SPLIT_PART_LEN
            && input.len() - index > MIN_SPLIT_PART_LEN
            && joins_split_base64_token(input, index)
        {
            normalized.push_str(&input[last_write..index]);
            last_write = index + 1;
        }
    }
    if last_write == 0 {
        return Cow::Borrowed(input);
    }
    normalized.push_str(&input[last_write..]);
    Cow::Owned(normalized)
}

fn joins_split_base64_token(input: &str, index: usize) -> bool {
    let bytes = input.as_bytes();
    if !is_base64_char(bytes[index - 1]) || !is_base64_char(bytes[index + 1]) {
        return false;
    }
    let left_start = index
        - bytes[..index]
            .iter()
            .rev()
            .take_while(|&&byte| is_base64_char(byte))
            .count();
    let right_end = token_end(bytes, index + 1);
    let left_len = index - left_start;
    if left_len < MIN_SPLIT_PART_LEN
        || right_end - (index + 1) < MIN_SPLIT_PART_LEN
        || left_len.is_multiple_of(4)
    {
        return false;
    }
    let len = right_end - left_start - 1;
    if len < MIN_BASE64_CANDIDATE_LEN || len % 4 == 1 {
        return false;
    }
    let candidate = [&input[left_start..index], &input[index + 1..right_end]].concat();
    decode_readable(&candidate).is_some()
}
