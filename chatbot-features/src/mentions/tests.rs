use super::{MAX_MENTION_TARGETS, normalized_targets, targets_with_prompt_names};
use crate::types::IncomingMentionTarget;

fn target(user_id: &str, nickname: &str, at: &[i64], len: i64) -> IncomingMentionTarget {
    IncomingMentionTarget {
        user_id: user_id.to_owned(),
        nickname: nickname.to_owned(),
        at: at.to_vec(),
        len,
    }
}

fn nicknames(targets: &[IncomingMentionTarget]) -> Vec<&str> {
    targets
        .iter()
        .map(|target| target.nickname.as_str())
        .collect()
}

#[test]
fn offsets_take_precedence_over_ordinal_order() {
    let prompt = "!채팅 😀 @첫번째 @두번째";
    let targets = [
        target("2", "attachment-second", &[12], 3),
        target("1", "attachment-first", &[7], 3),
    ];
    let got = targets_with_prompt_names(prompt, &targets);
    assert_eq!(nicknames(&got), ["attachment-second", "attachment-first"]);
}

#[test]
fn invalid_offsets_fall_back_to_ordinal_mentions() {
    let prompt = "!채팅 @첫번째 @두번째";
    let targets = [
        target("1", "attachment-first", &[99], 3),
        target("2", "attachment-second", &[], 3),
    ];
    let got = targets_with_prompt_names(prompt, &targets);
    assert_eq!(nicknames(&got), ["attachment-first", "attachment-second"]);
}

#[test]
fn metadata_nickname_wins_over_prompt_text() {
    let targets = [target("1", "metadata-name", &[99], 7)];
    let got = targets_with_prompt_names("!채팅 @공격자가쓴이름", &targets);
    assert_eq!(nicknames(&got), ["metadata-name"]);
}

#[test]
fn metadata_without_a_matching_mention_is_dropped() {
    let targets = [target("1", "stale-attachment", &[99], 3)];
    assert_eq!(
        targets_with_prompt_names("!프로필 1234567890", &targets),
        Vec::<IncomingMentionTarget>::new()
    );
}

#[test]
fn normalization_caps_lookup_amplification() {
    let targets: Vec<_> = (1..=MAX_MENTION_TARGETS + 4)
        .map(|index| target(&index.to_string(), "", &[], 0))
        .collect();
    assert_eq!(normalized_targets(&targets).len(), MAX_MENTION_TARGETS);
}

#[test]
fn prompt_matching_caps_and_deduplicates_first() {
    let mut targets: Vec<_> = (1..=MAX_MENTION_TARGETS + 2)
        .map(|index| target(&index.to_string(), "n", &[], 1))
        .collect();
    targets.push(target("1", "duplicate", &[], 1));
    let prompt = ["@a"; MAX_MENTION_TARGETS + 2].join(" ");
    assert_eq!(
        targets_with_prompt_names(&prompt, &targets).len(),
        MAX_MENTION_TARGETS
    );
}

#[test]
fn user_ids_are_canonical_positive_decimals() {
    let targets = [
        target(" 007 ", " padded ", &[1, 2], 3),
        target("0", "zero", &[], 1),
        target("7", "duplicate", &[], 1),
        target("+8", "signed", &[], 1),
        target("１２", "fullwidth", &[], 1),
        target("123456789012345678901", "too long", &[], 1),
        target("18446744073709551616", "overflow", &[], 1),
        target("18446744073709551615", "max", &[], 1),
    ];
    let got = normalized_targets(&targets);
    assert_eq!(
        got,
        [
            target("7", "padded", &[1, 2], 3),
            target("18446744073709551615", "max", &[], 1),
        ]
    );
}

#[test]
fn oversized_lengths_and_negative_offsets_find_no_name() {
    let targets = [
        target("1", "huge", &[0], i64::MAX),
        target("2", "negative", &[-1], 1),
    ];
    assert_eq!(
        nicknames(&targets_with_prompt_names("@a @b", &targets)),
        ["negative"]
    );
}
