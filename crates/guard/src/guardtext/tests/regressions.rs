use super::super::{
    RuleCallbacks, decode_candidates_with_context_for_protected,
    decode_candidates_with_context_for_rule_owner, decode_candidates_with_context_for_rules,
};

fn never(_: &str) -> bool {
    false
}

fn length_multiple_of_three(candidate: &str) -> bool {
    candidate.len().is_multiple_of(3)
}

#[test]
fn decoded_multibyte_text_keeps_candidate_scans_on_char_boundaries() {
    for input in [
        "worker-node-request-handler-shard-alpha-000069done",
        "cmVhZGFibGUgYmFzZTY0IGNhbmRpZGF0ZSBudW1iZXIgMTY=",
        "internalYXBwlication",
        "8J-YgA",
        "dGhldGljIHRleHQg8J-YgA",
        "64K07J28IOyggOuFgSA37Iuc7JeQIOqwleuCqOyXreyXkOyEnCDrp4zrgpjquLDroZwg7ZaI7Ja07JqULiDriqbsp4Ag66eI7IS47JqUIQ==",
    ] {
        assert!(
            decode_candidates_with_context_for_rules(input, Some(&never)).is_complete(),
            "{input}"
        );
        let _ = decode_candidates_with_context_for_rules(input, Some(&length_multiple_of_three));
        let always = |_: &str| true;
        let _ = decode_candidates_with_context_for_protected(
            input,
            Some(&never),
            Some(&|_, _, _, _| true),
        );
        let callbacks = RuleCallbacks {
            may_contribute: Some(&always),
            candidate_would_block: Some(&always),
            input_cannot_contribute: Some(&always),
            ..RuleCallbacks::default()
        };
        let _ = decode_candidates_with_context_for_rule_owner(input, callbacks, None);
    }
}
