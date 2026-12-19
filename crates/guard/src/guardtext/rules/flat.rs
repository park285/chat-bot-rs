use super::super::base64::is_encoded_value_byte;
use super::super::context::Entry;
use super::super::decode::{DecodeResult, DecodeStatus, has_explicit_decode_syntax};
use super::super::normal_form;
use super::super::normalize::normalize_encoding_syntax;
use super::super::work::{EVERY_READING, FlatVisitor, Matchers, Work};
use super::api::has_potential_rule_decode_surface;
use super::context::new_rule_context_decoder;

fn flat_reading_input_supported(input: &str) -> bool {
    !has_explicit_decode_syntax(input) && input.bytes().any(|byte| !is_encoded_value_byte(byte))
}

fn flat_base64_readings(piece: &str, work: &mut Work) -> DecodeResult {
    let mut decoder = new_rule_context_decoder(
        vec![piece.to_owned()],
        Matchers::contributing(Some(EVERY_READING)),
    );
    decoder.session.work = std::mem::take(work);
    decoder.visited.insert(piece.to_owned());
    decoder.queue.push(Entry {
        text: piece.to_owned(),
        depth: 0,
    });
    decoder.expand_rule_queue(true);
    *work = std::mem::take(&mut decoder.session.work);
    decoder.result()
}

fn flat_reading_stable(reading: &str) -> bool {
    !has_explicit_decode_syntax(reading)
        && normalize_encoding_syntax(reading) == reading
        && normal_form::nfkc_boundary_before(reading)
}

fn flat_reading_boundary(input: &str, end: usize) -> bool {
    end == input.len() || normal_form::nfkc_boundary_before(&input[end..])
}

fn encoded_piece_end(bytes: &[u8], start: usize) -> usize {
    start
        + bytes[start..]
            .iter()
            .take_while(|&&byte| is_encoded_value_byte(byte))
            .count()
}

fn stable_readings<'a>(
    piece: &'a str,
    decoded: &'a DecodeResult,
    work: &mut Work,
) -> Option<Vec<&'a str>> {
    let mut readings = Vec::with_capacity(decoded.candidates.len() + 1);
    readings.push(piece);
    for candidate in &decoded.candidates {
        if !flat_reading_stable(candidate)
            || !work.consume_context(&mut DecodeStatus::default(), candidate.len())
        {
            return None;
        }
        readings.push(candidate.as_str());
    }
    Some(readings)
}

pub fn walk_flat_base64_readings(input: &str, visit: FlatVisitor<'_>) -> bool {
    if !flat_reading_input_supported(input) {
        return false;
    }
    let bytes = input.as_bytes();
    let mut work = Work::default();
    let mut last = 0;
    let mut position = 0;
    while position < bytes.len() {
        if !is_encoded_value_byte(bytes[position]) {
            position += 1;
            continue;
        }
        let start = position;
        position = encoded_piece_end(bytes, start);
        let piece = &input[start..position];
        if !has_potential_rule_decode_surface(piece) {
            continue;
        }
        let decoded = flat_base64_readings(piece, &mut work);
        if !decoded.is_complete() {
            return false;
        }
        if decoded.candidates.is_empty() {
            continue;
        }
        if !flat_reading_boundary(input, position) || !visit(&[&input[last..start]]) {
            return false;
        }
        let Some(readings) = stable_readings(piece, &decoded, &mut work) else {
            return false;
        };
        if !visit(&readings) {
            return false;
        }
        last = position;
    }
    visit(&[&input[last..]])
}
