use super::super::base64 as b64;
use super::super::context::ContextDecoder;
use super::super::decode::{self, DecodeResult, Family, FamilyKind, round_robin};
use super::super::escapes;
use super::super::filtered::DecodePlan;
use super::super::scan::{SPAN_CONTEXT_DEDUP_MIN_INPUT_BYTES, Span};
use super::super::surface::has_plausible_short_rule_decode_surface;
use super::super::work::{
    Contribute, Matchers, SpanContextSeen, Work, consume_context_decode_scan,
};
use super::base64::short_rule_base64_spans;
use super::fast_path::decode_single_short_rule_context;
use super::hex::matching_short_hex_spans;
use super::short_batch::ShortReading;

pub(super) struct Proof<'p> {
    pub cannot_contribute: Option<Contribute<'p>>,
    pub work: Option<&'p mut Work>,
}

impl Proof<'_> {
    fn excludes(&self, input: &str, normalized: &str) -> bool {
        self.cannot_contribute
            .is_some_and(|cannot| cannot(input) && (normalized.is_empty() || cannot(normalized)))
    }
}

pub(super) struct RuleRoots<'a> {
    pub input: &'a str,
    pub normalized: &'a str,
    pub original_potential: bool,
}

pub(super) fn decode_rule_context(
    roots: &RuleRoots<'_>,
    matchers: Matchers<'_>,
    proof: Proof<'_>,
) -> DecodeResult {
    let needs_normalization = !roots.normalized.is_empty();
    if !roots.original_potential && !needs_normalization {
        return DecodeResult::default();
    }
    let single = if roots.original_potential && !needs_normalization && proof.work.is_none() {
        decode_single_short_rule_context(roots.input, matchers.contribute)
    } else {
        None
    };
    if !single.as_ref().is_some_and(DecodeResult::is_complete)
        && proof.excludes(roots.input, roots.normalized)
    {
        return DecodeResult::default();
    }
    if let Some(single) = single {
        return single;
    }
    let normalized_potential = needs_normalization
        && (decode::has_potential_decode_surface(roots.normalized)
            || has_plausible_short_rule_decode_surface(roots.normalized));
    if !roots.original_potential && !normalized_potential {
        return DecodeResult::default();
    }
    let mut decode_roots = vec![roots.input.to_owned()];
    if normalized_potential {
        decode_roots.push(roots.normalized.to_owned());
    }
    new_rule_context_decoder(decode_roots, matchers).decode_rule_roots(proof.work)
}

pub(super) fn new_rule_context_decoder(
    roots: Vec<String>,
    matchers: Matchers<'_>,
) -> ContextDecoder<'_> {
    let seen = roots
        .iter()
        .find(|root| root.len() >= SPAN_CONTEXT_DEDUP_MIN_INPUT_BYTES)
        .map_or_else(SpanContextSeen::default, |root| {
            SpanContextSeen::for_input(root)
        });
    let mut decoder = ContextDecoder::new(matchers, Work::default(), roots);
    decoder.seen = seen;
    decoder
}

impl ContextDecoder<'_> {
    pub(super) fn decode_rule_roots(mut self, work: Option<&mut Work>) -> DecodeResult {
        let Some(work) = work else {
            self.enqueue_roots();
            self.expand_rule_queue(false);
            return self.result();
        };
        self.session.work = std::mem::take(work);
        self.enqueue_roots();
        self.expand_rule_queue(false);
        *work = std::mem::take(&mut self.session.work);
        self.result()
    }

    pub(super) fn expand_rule_queue(&mut self, stop_on_status: bool) {
        while (!stop_on_status || self.session.complete())
            && let Some(entry) = self.queue.pop_front()
        {
            let standard = self.decode_context_surfaces(&entry, DecodePlan::Rule);
            if self.session.complete() && !standard {
                let readings = self.decode_short_rule_surfaces(&entry.text);
                self.admit_short_rule_readings(&entry, readings);
            }
        }
    }

    fn decode_short_rule_surfaces(&mut self, input: &str) -> Vec<ShortReading> {
        let base64_spans = short_rule_base64_spans(&mut self.session, &mut self.seen, input);
        let hex_spans = matching_short_hex_spans(&mut self.session, input);
        let mut families = [
            Family::new(FamilyKind::Base64, input, base64_spans),
            Family::new(FamilyKind::Hex, input, hex_spans),
        ];
        let mut readings = Vec::new();
        for index in round_robin(&families) {
            if !consume_context_decode_scan(&mut self.scans, &mut self.session.status) {
                return readings;
            }
            let family = &mut families[index];
            let mut span = family.current();
            let Some(decoded) = family
                .attempt()
                .filter(|decoded| b64::is_readable_str(decoded))
            else {
                continue;
            };
            if family.kind == FamilyKind::Hex {
                span.start = escapes::contextual_hex_start(input, span.start);
            }
            readings.push(ShortReading {
                span,
                projected: Span::new(0, 0),
                decoded,
            });
        }
        readings
    }
}
