use super::super::contribution::{
    Reading, embedded_context_contributes, matching_contextual_decoded_contribution,
    matching_decoded_contribution_details,
};
use super::super::decode::{
    DecodeResult, DecodeStatus, MAX_DECODE_SCANS, MAX_DECODED_CANDIDATE_LEN, Span,
};
use super::super::escapes::{self, SHORT_HEX_PAYLOAD};
use super::super::work::{MAX_PROTECTED_DECODE_TRIES, Session};

const MAX_SHORT_HEX_BYTES: usize = 4;

fn decoded_hex_byte_count(payload: &str) -> usize {
    payload
        .bytes()
        .filter(|&byte| escapes::is_hex(byte))
        .count()
        / 2
}

pub fn short_rule_hex_spans(input: &str) -> Vec<Span> {
    escapes::standard_hex_spans(input, &SHORT_HEX_PAYLOAD)
        .into_iter()
        .filter(|span| decoded_hex_byte_count(span.of(input)) < MAX_SHORT_HEX_BYTES)
        .collect()
}

pub(super) fn matching_short_hex_spans(session: &mut Session<'_>, input: &str) -> Vec<Span> {
    let matches = escapes::hex_spans(input, &SHORT_HEX_PAYLOAD, MAX_PROTECTED_DECODE_TRIES + 1);
    let mut spans = Vec::new();
    for &span in &matches {
        if decoded_hex_byte_count(span.of(input)) >= MAX_SHORT_HEX_BYTES {
            continue;
        }
        let Some(decoded) = escapes::decode_hex_readable(span.of(input)) else {
            continue;
        };
        if !session.consume_decode(span.len()) {
            break;
        }
        let Some(contributes) = short_hex_contributes(
            session,
            Reading {
                input,
                span,
                decoded: &decoded,
            },
        ) else {
            break;
        };
        if contributes {
            spans.push(span);
        }
        if spans.len() > MAX_DECODE_SCANS || !session.complete() {
            break;
        }
    }
    if matches.len() > MAX_PROTECTED_DECODE_TRIES {
        session.merge(DecodeStatus::SCAN_LIMIT);
    }
    spans
}

fn short_hex_contributes(session: &mut Session<'_>, reading: Reading<'_>) -> Option<bool> {
    let (contributes, nested, status) =
        matching_decoded_contribution_details(reading.decoded, session.matchers.contribute);
    session.merge(status);
    if contributes || !session.complete() {
        return Some(contributes);
    }
    short_hex_context_contributes(session, reading, &nested)
}

fn short_hex_context_contributes(
    session: &mut Session<'_>,
    reading: Reading<'_>,
    nested: &DecodeResult,
) -> Option<bool> {
    let context = Reading {
        span: Span::new(
            escapes::contextual_hex_start(reading.input, reading.span.start),
            reading.span.end,
        ),
        ..reading
    };
    let context_bytes = context.context_bytes();
    let contributes = if let Some(embedded) = session.matchers.embedded {
        embedded_context_contributes(session, context, nested, embedded)
    } else {
        if !session.consume_context(context_bytes) {
            return None;
        }
        let contribute = session.matchers.contribute;
        let (contributes, status) = matching_contextual_decoded_contribution(
            &mut session.work,
            context,
            nested,
            contribute,
        );
        session.merge(status);
        contributes
    };
    if contributes && context_bytes > MAX_DECODED_CANDIDATE_LEN {
        session.merge(DecodeStatus::BYTE_LIMIT);
        return None;
    }
    Some(contributes)
}
