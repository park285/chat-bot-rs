use std::collections::HashSet;

use super::super::base64::{self as b64, decode_readable};
use super::super::contribution::{contextual_match_surface, looks_like_embedded_base64};
use super::super::decode::{self, Span, replace_span};
use super::super::escapes;
use super::super::filtered::{
    Charge, EmbeddedMode, SpanPolicy, Spans, append_embedded_span, base64_alphabet_end,
    base64_prefix_excludes, base64_unreadable_prefix, http_url_path_base64_segments,
};
use super::super::semantic::declared_non_text_data_payload;
use super::super::work::{Session, SpanContextSeen};
use super::context::{
    MAX_SHORT_BASE64_CANDIDATE_LEN, MIN_REGION_INTERIOR_BASE64_LEN, MIN_SHORT_BASE64_LEN,
};
use super::hex::short_rule_hex_spans;

const SHORT_POLICY: SpanPolicy = SpanPolicy {
    charge: Charge::PerAttempt,
    strict: true,
    match_context: true,
    emit_non_contributing: false,
    mode: EmbeddedMode::DirectOrContext,
};

struct ShortSpans<'i> {
    spans: Spans<'i>,
    seen: HashSet<Span>,
}

pub fn short_rule_base64_spans(
    session: &mut Session<'_>,
    seen: &mut SpanContextSeen,
    input: &str,
) -> Vec<Span> {
    let mut out = ShortSpans {
        spans: Spans::new(input),
        seen: HashSet::new(),
    };
    let mut position = 0;
    while position < input.len() && !out.spans.full() && session.complete() {
        let (candidate, next) = b64::next_candidate(input, position);
        position = next;
        if candidate.len() < MIN_SHORT_BASE64_LEN {
            continue;
        }
        let whole = Span::from(candidate);
        if seen.duplicate(input, whole) {
            continue;
        }
        let segments = http_url_path_base64_segments(input, whole, MIN_SHORT_BASE64_LEN)
            .unwrap_or_else(|| vec![whole]);
        for segment in segments {
            append_short_whole(session, &mut out, segment);
            if !session.complete() {
                break;
            }
        }
    }
    out.spans.list
}

fn append_short_whole(session: &mut Session<'_>, out: &mut ShortSpans<'_>, whole: Span) {
    let input = out.spans.input;
    if declared_non_text_data_payload(input, whole.start) {
        return;
    }
    let value = whole.of(input);
    let whole_readable = if value.len() <= MAX_SHORT_BASE64_CANDIDATE_LEN {
        append_short_readable_whole(session, &mut out.spans, whole)
    } else {
        readable_base64_span(session, input, whole)
    };
    if whole_readable || !looks_like_embedded_base64(value) || !session.complete() {
        return;
    }
    out.seen.insert(whole);
    append_short_interiors(session, out, whole);
}

fn append_short_interiors(session: &mut Session<'_>, out: &mut ShortSpans<'_>, whole: Span) {
    let input = out.spans.input;
    let minimum = if session.work.region_interiors {
        MIN_REGION_INTERIOR_BASE64_LEN
    } else {
        MIN_SHORT_BASE64_LEN
    };
    let alphabet_end = base64_alphabet_end(input, whole);
    let mut start = whole.start;
    while start + minimum <= whole.end && !out.spans.full() && session.complete() {
        let maximum_end = whole.end.min(start + MAX_SHORT_BASE64_CANDIDATE_LEN);
        let prefix_end = start.max(maximum_end.min(alphabet_end));
        let Some(unreadable) = base64_unreadable_prefix(session, &input[start..prefix_end]) else {
            break;
        };
        let mut end = maximum_end;
        while end >= start + minimum && !out.spans.full() {
            let span = Span::new(start, end);
            let skipped = span == whole
                || base64_prefix_excludes(unreadable, end.min(alphabet_end).saturating_sub(start));
            end -= 1;
            if skipped {
                continue;
            }
            append_matching_short_span(session, out, span);
            if !session.complete() {
                break;
            }
        }
        start += 1;
    }
}

fn append_short_readable_whole(
    session: &mut Session<'_>,
    spans: &mut Spans<'_>,
    whole: Span,
) -> bool {
    let previous = spans.list.len();
    let policy = SpanPolicy {
        charge: Charge::ReadableOnly,
        ..SHORT_POLICY
    };
    let readable = append_embedded_span(session, spans, whole, policy);
    if !readable || spans.list.len() != previous || !session.complete() {
        return readable;
    }
    let decoded = b64::decode_base64_candidate(whole.of(spans.input))
        .map(|decoded| String::from_utf8_lossy(&decoded).into_owned());
    if let Some(decoded) = decoded
        && nested_short_context_may_contribute(session, spans.input, whole, &decoded)
    {
        spans.list.push(whole);
    }
    readable
}

fn nested_short_context_may_contribute(
    session: &mut Session<'_>,
    input: &str,
    outer: Span,
    decoded: &str,
) -> bool {
    let mut unexplored = false;
    let mut position = 0;
    while position < decoded.len() && session.complete() {
        let (candidate, next) = b64::next_candidate(decoded, position);
        position = next;
        if candidate.len() < MIN_SHORT_BASE64_LEN
            || candidate.len() > MAX_SHORT_BASE64_CANDIDATE_LEN
        {
            continue;
        }
        let Some(inner) = decode_readable(candidate.value(decoded)) else {
            continue;
        };
        if !session.consume_decode(candidate.len()) {
            return false;
        }
        let nested = replace_span(decoded, candidate.into(), &inner);
        let surface = contextual_match_surface(input, outer, &nested);
        if !session.consume_context(surface.len()) {
            return false;
        }
        if session.matchers.accepts(&surface) {
            return true;
        }
        unexplored = unexplored || has_decodable_short_rule_decode_surface(&nested);
    }
    if unexplored {
        session.merge(decode::DecodeStatus::DEPTH_LIMIT);
    }
    false
}

fn readable_base64_span(session: &mut Session<'_>, input: &str, span: Span) -> bool {
    if span.len() % 4 == 1 || decode_readable(span.of(input)).is_none() {
        return false;
    }
    session.consume_decode(span.len())
}

fn append_matching_short_span(session: &mut Session<'_>, out: &mut ShortSpans<'_>, span: Span) {
    if !out.seen.insert(span) {
        return;
    }
    let previous = out.spans.list.len();
    let readable = append_embedded_span(session, &mut out.spans, span, SHORT_POLICY);
    if !readable || out.spans.list.len() != previous || !session.complete() {
        return;
    }
    let input = out.spans.input;
    let Some(decoded) = decode_readable(span.of(input)) else {
        return;
    };
    if nested_short_context_may_contribute(session, input, span, &decoded) {
        out.spans.list.push(span);
    }
}

pub fn has_decodable_short_rule_decode_surface(input: &str) -> bool {
    if escapes::contains_hex_fold(input)
        && short_rule_hex_spans(input)
            .iter()
            .any(|span| span.end > span.start)
    {
        return true;
    }
    b64::candidates(input)
        .filter(|candidate| candidate.len() >= MIN_SHORT_BASE64_LEN)
        .any(|candidate| {
            let value = candidate.value(input);
            if value.len() > MAX_SHORT_BASE64_CANDIDATE_LEN {
                looks_like_embedded_base64(value)
            } else {
                decode_readable(value).is_some()
            }
        })
}

pub fn plausible_short_base64_value(value: &str) -> bool {
    looks_like_embedded_base64(value) || decode_readable(value).is_some()
}
