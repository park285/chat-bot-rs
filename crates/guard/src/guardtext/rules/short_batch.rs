use super::super::admission::contextual_admission_candidate;
use super::super::base64 as b64;
use super::super::context::{ContextDecoder, Entry};
use super::super::decode::{self, DecodeStatus};
use super::super::scan::Span;
use super::super::surface::has_decodable_short_rule_decode_surface;

pub(super) struct ShortReading {
    pub span: Span,
    pub projected: Span,
    pub decoded: String,
}

fn independent_short_readings(input: &str, readings: &[ShortReading]) -> bool {
    let mut position = 0;
    for reading in readings {
        if reading.span.start < position {
            return false;
        }
        while position < reading.span.start {
            position = b64::next_candidate(input, position).1;
        }
        if position != reading.span.start
            || b64::next_candidate(input, position).1 != reading.span.end
        {
            return false;
        }
        position = reading.span.end;
    }
    true
}

fn project_readings(input: &str, readings: &mut [ShortReading]) -> String {
    let mut projection = String::with_capacity(input.len());
    let mut position = 0;
    for reading in readings.iter_mut() {
        projection.push_str(&input[position..reading.span.start]);
        position = reading.span.end;
        let start = projection.len();
        projection.push_str(&reading.decoded);
        reading.projected = Span::new(start, projection.len());
    }
    projection.push_str(&input[position..]);
    projection
}

impl ContextDecoder<'_> {
    pub(super) fn admit_short_rule_readings(
        &mut self,
        current: &Entry,
        mut readings: Vec<ShortReading>,
    ) {
        if readings.len() < 2
            || !self.session.complete()
            || !independent_short_readings(&current.text, &readings)
        {
            for reading in &readings {
                self.admit_contextual(current, reading.span, &reading.decoded);
            }
            return;
        }
        if !self.session.consume_context(current.text.len()) {
            return;
        }
        let projected = project_readings(&current.text, &mut readings);
        for reading in &readings {
            self.admit_contextual(current, reading.span, &reading.decoded);
        }
        for reading in &readings {
            let Some(window) = self.admit_matching_short_context(current, &projected, reading)
            else {
                continue;
            };
            if decode::has_potential_decode_surface(&reading.decoded)
                || has_decodable_short_rule_decode_surface(&reading.decoded)
                || self.rule_expansion_cross_boundary_may_contribute(&projected, reading.projected)
            {
                self.defer_rule_expansion(current, window);
            }
        }
    }

    fn admit_matching_short_context(
        &mut self,
        current: &Entry,
        input: &str,
        reading: &ShortReading,
    ) -> Option<String> {
        let Some(window) =
            contextual_admission_candidate(input, reading.projected, &reading.decoded)
        else {
            self.session.merge(DecodeStatus::BYTE_LIMIT);
            return None;
        };
        if !self.session.consume_context(window.len()) {
            return None;
        }
        if self.session.matchers.matches(&window) {
            self.admit(current, window.clone());
        }
        Some(window)
    }
}
