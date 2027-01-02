use super::decode::MAX_DECODED_CANDIDATE_LEN;
use super::normalize::is_join_separator;
use super::scan::Span;

const ADMISSION_CONTEXT_UNITS: usize = 256;
pub(super) const ADMISSION_SEPARATOR_KEEP: usize = 8;
const ADMISSION_RAW_BYTES_PER_SIDE: usize = MAX_DECODED_CANDIDATE_LEN;

pub(super) fn contextual_admission_candidate(
    input: &str,
    span: Span,
    decoded: &str,
) -> Option<String> {
    contextual_admission_details(input, span, decoded).map(|(contextual, _)| contextual)
}

pub(super) fn contextual_admission_details(
    input: &str,
    span: Span,
    decoded: &str,
) -> Option<(String, Span)> {
    let prefix = &input[..span.start];
    let suffix = &input[span.end..];
    let prefix_start = admission_window_start(prefix)?;
    let suffix_end = admission_window_end(suffix)?;
    let mut contextual =
        String::with_capacity(prefix.len() - prefix_start + decoded.len() + suffix_end);
    write_collapsed_separator_runs(&mut contextual, &prefix[prefix_start..], true);
    let start = contextual.len();
    contextual.push_str(decoded);
    write_collapsed_separator_runs(&mut contextual, &suffix[..suffix_end], false);
    Some((contextual, Span::new(start, start + decoded.len())))
}

fn admission_window_start(text: &str) -> Option<usize> {
    let mut chars = text.char_indices().rev().peekable();
    let mut position = text.len();
    let mut units = 0;
    while units < ADMISSION_CONTEXT_UNITS {
        let Some((index, value)) = chars.next() else {
            break;
        };
        position = index;
        if is_join_separator(value) {
            while let Some((index, _)) = chars.next_if(|&(_, value)| is_join_separator(value)) {
                position = index;
            }
        }
        units += 1;
    }
    (text.len() - position <= ADMISSION_RAW_BYTES_PER_SIDE).then_some(position)
}

fn admission_window_end(text: &str) -> Option<usize> {
    let mut chars = text.char_indices().peekable();
    let mut position = 0;
    let mut units = 0;
    while units < ADMISSION_CONTEXT_UNITS {
        let Some((index, value)) = chars.next() else {
            break;
        };
        position = index + value.len_utf8();
        if is_join_separator(value) {
            while let Some((index, value)) = chars.next_if(|&(_, value)| is_join_separator(value)) {
                position = index + value.len_utf8();
            }
        }
        units += 1;
    }
    (position <= ADMISSION_RAW_BYTES_PER_SIDE).then_some(position)
}

fn write_collapsed_separator_runs(builder: &mut String, window: &str, keep_run_tail: bool) {
    let mut rest = window;
    while let Some(value) = rest.chars().next() {
        if !is_join_separator(value) {
            builder.push(value);
            rest = &rest[value.len_utf8()..];
            continue;
        }
        let run_len = rest
            .char_indices()
            .find(|&(_, value)| !is_join_separator(value))
            .map_or(rest.len(), |(index, _)| index);
        let run = &rest[..run_len];
        builder.push_str(kept_separators(run, keep_run_tail));
        rest = &rest[run_len..];
    }
}

fn kept_separators(run: &str, keep_run_tail: bool) -> &str {
    let count = run.chars().count();
    if count <= ADMISSION_SEPARATOR_KEEP {
        return run;
    }
    if keep_run_tail {
        let skip = run
            .char_indices()
            .nth(count - ADMISSION_SEPARATOR_KEEP)
            .map_or(0, |(index, _)| index);
        return &run[skip..];
    }
    let keep = run
        .char_indices()
        .nth(ADMISSION_SEPARATOR_KEEP)
        .map_or(run.len(), |(index, _)| index);
    &run[..keep]
}
