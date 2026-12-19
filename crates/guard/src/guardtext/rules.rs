mod api;
mod base64;
mod context;
mod expansion;
mod flat;
mod hex;
mod preflight;
mod short_batch;
mod space;
#[cfg(test)]
mod tests;

pub use api::{
    RuleCallbacks, decode_candidates_with_context_for_rule_owner,
    decode_candidates_with_context_for_rules, decoded_candidate_fits_budget,
    has_potential_rule_decode_surface, prepare_rule_input,
};
pub(super) use base64::short_rule_base64_spans;
pub(super) use context::decode_single_short_rule_context;
pub use flat::walk_flat_base64_readings;
pub(super) use space::normalize_single_space_base64;
