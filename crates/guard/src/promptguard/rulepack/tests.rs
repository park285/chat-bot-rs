use super::super::DEFAULT_RULEPACKS;
use super::super::engine::Engine;
use super::super::policy::CompiledPolicy;
use super::super::segments::TextSegment;
use super::super::types::Decision;
use super::compile::compile_rules;
use super::load::{decode_dir, decode_file};
use super::raw::RawRule;
use super::{RulepackSource, load_rulepacks};

#[test]
fn embedded_rulepacks_load() {
    let compiled = load_rulepacks(&RulepackSource::Embedded(&DEFAULT_RULEPACKS), None)
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(compiled.rules.len(), 33);
}

fn rule_engine(view: &str, rule: RawRule) -> Engine {
    let rules = compile_rules(&[RawRule {
        id: view.to_owned(),
        view: view.to_owned(),
        weight: 2.0,
        max_occurrences: 3,
        ..rule
    }])
    .expect("compile rule");
    Engine::new(
        CompiledPolicy {
            review_threshold: 0.25,
            block_threshold: 0.5,
            min_block_families: 1,
            segment_multipliers: [0.5; 4],
            view_multipliers: [0.25; 5],
        },
        rules,
    )
}

#[test]
fn raw_regex_uses_normalization_only_after_a_miss() {
    let engine = rule_engine(
        "raw",
        RawRule {
            rule_type: "regex".to_owned(),
            pattern: "가[ab]".to_owned(),
            ..RawRule::default()
        },
    );
    let rule = &engine.rules[0];
    for (input, expected) in [
        ("가Ａ 가B 가a", ["가B", "가a"]),
        ("ㄱㅏＡ 가Ｂ", ["가a", "가b"]),
    ] {
        let first = rule.match_segment(&TextSegment::plain(input), engine.cx(), 0);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].span, expected[0].as_bytes());

        let result = engine.evaluate_parts(&[input]);
        assert_eq!(result.decision, Decision::Block);
        assert_eq!(result.hits.len(), expected.len());
        for (hit, span) in result.hits.iter().zip(expected) {
            assert_eq!(hit.span, span.as_bytes());
            assert_eq!(hit.weight.to_bits(), 0.25_f64.to_bits());
        }
    }

    for (input, expected) in [
        ("가a 가B 가b 가A", ["가a", "가B", "가b"]),
        ("ㄱㅏＡ 가Ｂ 가Ａ 가Ｂ", ["가a", "가b", "가a"]),
    ] {
        let result = engine.evaluate_parts(&[input]);
        let spans: Vec<_> = result.hits.iter().map(|hit| hit.span.as_slice()).collect();
        assert_eq!(spans, expected.map(str::as_bytes), "{input}");
    }

    let aggregate = engine.evaluate_parts(&["가", "Ａ"]);
    assert_eq!(aggregate.decision, Decision::Review);
    assert_eq!(aggregate.hits.len(), 1);
    assert_eq!(aggregate.hits[0].span, "가a".as_bytes());
}

#[test]
fn raw_phrases_follow_rule_order_and_utf8_token_boundaries() {
    let engine = rule_engine(
        "raw",
        RawRule {
            rule_type: "phrases".to_owned(),
            match_mode: "token".to_owned(),
            phrases: vec!["가".to_owned(), "다".to_owned(), "cat".to_owned()],
            ..RawRule::default()
        },
    );
    let rule = &engine.rules[0];
    let segment = TextSegment::plain("나가 가나 다 가 가 ＣＡＴ");
    let first = rule.match_segment(&segment, engine.cx(), 0);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].span, "가".as_bytes());

    let result = engine.evaluate_parts(&["나가 가나 다 가 가 ＣＡＴ"]);
    assert_eq!(result.hits.len(), 2);
    assert_eq!(result.hits[0].span, "가".as_bytes());
    assert_eq!(result.hits[1].span, "다".as_bytes());

    let fallback = engine.evaluate_parts(&["나가 가나 ＣＡＴ"]);
    assert_eq!(fallback.decision, Decision::Review);
    assert_eq!(fallback.hits.len(), 1);
    assert_eq!(fallback.hits[0].span, b"cat");
}

#[test]
fn rules_without_mandatory_literals_still_match_alongside_filtered_rules() {
    let mut engine = rule_engine(
        "norm",
        RawRule {
            rule_type: "phrases".to_owned(),
            match_mode: "substring".to_owned(),
            phrases: vec!["다른 내용".to_owned()],
            ..RawRule::default()
        },
    );
    engine.rules.extend(
        compile_rules(&[RawRule {
            id: "digits".to_owned(),
            view: "raw".to_owned(),
            rule_type: "regex".to_owned(),
            pattern: "[0-9]{3}".to_owned(),
            weight: 2.0,
            ..RawRule::default()
        }])
        .expect("compile digits"),
    );
    let evaluation = Engine::new(engine.policy, engine.rules).evaluate_parts(&["숫자 234"]);
    assert_eq!(evaluation.hits.len(), 1);
    assert_eq!(evaluation.hits[0].span, b"234");
}

#[test]
fn joined_windows_keep_split_literals_but_drop_stale_hits_after_clipping() {
    let engine = rule_engine(
        "aggregate_joined",
        RawRule {
            rule_type: "phrases".to_owned(),
            match_mode: "substring".to_owned(),
            phrases: vec!["가나다".to_owned(), "라마바".to_owned()],
            ..RawRule::default()
        },
    );
    let evaluation = engine.evaluate_parts(&["첫째", "가", "", "나", "다"]);
    let hits: Vec<_> = evaluation
        .hits
        .iter()
        .map(|hit| hit.span.as_slice())
        .collect();
    assert_eq!(hits, ["가나다".as_bytes()]);

    let barrier = "글".repeat(256);
    let evaluation = engine.evaluate_parts(&["가", "나다", &barrier, "라", "마바"]);
    let hits: Vec<_> = evaluation
        .hits
        .iter()
        .map(|hit| hit.span.as_slice())
        .collect();
    assert_eq!(hits, ["가나다", "가나다", "라마바"].map(str::as_bytes));

    let clipped = format!("{barrier}라마바끝부분");
    let evaluation = engine.evaluate_parts(&["가", &clipped, "끝"]);
    let hits: Vec<_> = evaluation
        .hits
        .iter()
        .map(|hit| hit.span.as_slice())
        .collect();
    assert_eq!(hits, ["라마바", "라마바"].map(str::as_bytes));
}

#[test]
fn a_suffix_literal_matches_before_a_longer_prefix_is_complete() {
    let engine = rule_engine(
        "norm",
        RawRule {
            rule_type: "phrases".to_owned(),
            match_mode: "substring".to_owned(),
            phrases: vec!["가나다라".to_owned(), "나다".to_owned()],
            ..RawRule::default()
        },
    );
    let evaluation = engine.evaluate_parts(&["가나다"]);
    assert_eq!(evaluation.hits.len(), 1);
    assert_eq!(evaluation.hits[0].span, "나다".as_bytes());
}

#[test]
fn multibyte_literals_match_once_at_every_offset_in_a_long_view() {
    let literal = "가나다라마바사";
    let engine = rule_engine(
        "norm",
        RawRule {
            rule_type: "phrases".to_owned(),
            match_mode: "substring".to_owned(),
            phrases: vec![literal.to_owned()],
            ..RawRule::default()
        },
    );
    for offset in 0..=128 {
        let input = format!(
            "{}{literal}{}",
            "!".repeat(offset),
            "!".repeat(128 - offset)
        );
        let evaluation = engine.evaluate_parts(&[&input]);
        assert_eq!(evaluation.hits.len(), 1, "{offset}");
        assert_eq!(evaluation.hits[0].span, literal.as_bytes(), "{offset}");
    }
}

#[test]
fn rulepack_files_are_found_recursively_in_byte_order() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rules = "version: 3\nkind: rules\nrules: []\n";
    std::fs::create_dir(dir.path().join("sub")).expect("subdir");
    for name in ["b.yaml", "a.yml", "c.txt", "sub/A.YML"] {
        std::fs::write(dir.path().join(name), rules).expect("write");
    }
    let files = decode_dir(dir.path()).unwrap_or_else(|error| panic!("{error}"));
    let names: Vec<String> = files
        .iter()
        .map(|file| file.path.rsplit('/').next().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(names, ["a.yml", "b.yaml", "A.YML"]);
}

#[test]
fn unknown_rule_types_are_rejected() {
    let rule = RawRule {
        id: "x".to_owned(),
        rule_type: "unknown".to_owned(),
        weight: 1.0,
        ..RawRule::default()
    };
    let error = compile_rules(&[rule]).expect_err("unknown type must fail");
    assert!(error.contains(r#"unknown rule type "unknown""#), "{error}");
}

#[test]
fn double_escaped_patterns_are_rejected() {
    let source = r"version: 3
kind: rules
rules:
  - id: bad
    type: regex
    action: block
    pattern: '(시스템).{0,12}(따르지\\s*마)'
    weight: 1.0
";
    assert!(decode_file("test.yml", source).is_err());
}

#[test]
fn generic_blocked_phrases_are_rejected() {
    let source = "version: 3
kind: rules
rules:
  - id: bad
    type: phrases
    action: block
    phrases:
      - roleplay
    weight: 1.0
";
    assert!(decode_file("test.yml", source).is_err());
}
