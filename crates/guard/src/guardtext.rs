mod admission;
mod base64;
mod confusables;
mod context;
mod contribution;
mod decode;
mod escapes;
mod filtered;
mod html;
mod inflate;
mod jamo;
mod normal_form;
mod normalize;
mod oversize;
mod regions;
mod rules;
mod semantic;
mod unicode17;
mod work;

#[cfg(test)]
mod tests;

pub use base64::decode_base64_candidate;
pub use context::{
    EMBEDDED_CONTEXT_RADIUS_BYTES, decode_candidates_with_context,
    decode_candidates_with_context_for_protected,
};
pub use decode::{DecodeResult, DecodeStatus};
pub use normalize::{
    Views, compose_jamo_sequences, join_short_separators, normalize,
    normalize_ascii_byte_replacement, normalize_fragment, normalize_view, normalize_views,
    sanitize_utf8, strip_format_and_combining,
};
pub use regions::{
    RegionContext, RegionExpansion, RegionStep, RuleDecodeRegion, RuleRegionDecoder,
    has_independent_rule_regions, reading_needs_region_context, region_end_is_stable,
    rule_decode_inputs, rule_region_context,
};
pub use work::{SHARE_UNITS_PER_BYTE, Share, WorkUnits};
pub fn is_letter(value: char) -> bool {
    unicode17::is_letter(value)
}

pub fn is_number(value: char) -> bool {
    unicode17::is_number(value)
}

pub fn is_mark(value: char) -> bool {
    unicode17::is_mark(value)
}

pub fn is_space_separator_punct_or_symbol(value: char) -> bool {
    unicode17::is_space(value)
        || unicode17::is_separator(value)
        || unicode17::is_punct_or_symbol(value)
}

pub use rules::{
    RuleCallbacks, decode_candidates_with_context_for_rule_owner,
    decode_candidates_with_context_for_rules, decoded_candidate_fits_budget,
    has_potential_rule_decode_surface, prepare_rule_input, walk_flat_base64_readings,
};
