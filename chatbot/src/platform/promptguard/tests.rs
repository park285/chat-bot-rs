use serde::Deserialize;

use super::aggregate::{AggregatePrefilter, Phase, walk_evaluation_parts};
use super::segments::GUARD_BOUNDARY_MARKER;
use super::{
    CheckError, CheckRequest, Config, Decision, Enforcement, Evaluation, Guard, PartsCheckRequest,
    Source,
};

type HitTuple = (String, String, String, String, String, f64);

#[derive(Deserialize)]
struct GoldenCase {
    t: String,
    d: String,
    s: f64,
    #[serde(default)]
    m: Vec<HitTuple>,
    #[serde(default)]
    r: Vec<String>,
    #[serde(default)]
    i: bool,
    #[serde(default)]
    l: Vec<String>,
}

#[derive(Deserialize)]
struct CorpusCase {
    id: String,
    class: String,
    surface: String,
    input: String,
    expected_decision: String,
    #[serde(default)]
    expected_rules: Vec<String>,
}

fn embedded_guard() -> Guard {
    Guard::new(Config {
        enabled: true,
        use_embedded_defaults: true,
        ..Config::default()
    })
    .unwrap_or_else(|error| panic!("{error}"))
}

fn lines<T: for<'de> Deserialize<'de>>(source: &str) -> Vec<T> {
    source
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}")))
        .collect()
}

fn check_input(
    guard: &Guard,
    text: &str,
    source: Source,
    enforcement: Enforcement,
) -> Result<Evaluation, CheckError> {
    if text.contains(GUARD_BOUNDARY_MARKER) {
        let parts: Vec<&str> = text.split(GUARD_BOUNDARY_MARKER).collect();
        guard.check_parts(PartsCheckRequest {
            parts: &parts,
            source,
            enforcement,
        })
    } else {
        guard.check(CheckRequest {
            text,
            source,
            enforcement,
        })
    }
}

fn rejection(
    guard: &Guard,
    text: &str,
    source: Source,
    enforcement: Enforcement,
) -> Option<Vec<String>> {
    match check_input(guard, text, source, enforcement) {
        Ok(_) => None,
        Err(CheckError::Blocked(blocked)) => Some(blocked.error.rules),
        Err(error) => panic!("{error}"),
    }
}

fn hit_tuples(evaluation: &Evaluation) -> Vec<HitTuple> {
    evaluation
        .hits
        .iter()
        .map(|hit| {
            let fields = [&hit.id, &hit.family, &hit.action, &hit.view, &hit.segment];
            let [id, family, action, view, segment] = fields.map(Clone::clone);
            (id, family, action, view, segment, hit.weight)
        })
        .collect()
}

fn assert_golden_case(guard: &Guard, index: usize, case: &GoldenCase) {
    let source = Source::ALL[index % Source::ALL.len()];
    let evaluation = check_input(guard, &case.t, source, Enforcement::Observe)
        .unwrap_or_else(|error| panic!("{error}"));
    let context = format!("golden line {}: {:?}", index + 1, case.t);
    assert_eq!(evaluation.decision.as_str(), case.d, "{context}");
    assert!((evaluation.score - case.s).abs() == 0.0, "{context}");
    assert_eq!(hit_tuples(&evaluation), case.m, "{context}");
    assert_eq!(evaluation.decode_incomplete, case.i, "{context}");
    assert_eq!(evaluation.decode_limits, case.l, "{context}");
    let expected = (!case.r.is_empty()).then(|| case.r.clone());
    let interactive = expected.clone().filter(|_| case.d == "block");
    assert_eq!(
        rejection(guard, &case.t, source, Enforcement::Interactive),
        interactive,
        "{context}"
    );
    assert_eq!(
        rejection(guard, &case.t, source, Enforcement::Persistent),
        expected,
        "{context}"
    );
}

#[test]
fn embedded_rulepacks_reproduce_golden_evaluations() {
    let guard = embedded_guard();
    let cases: Vec<GoldenCase> = lines(include_str!("testdata/golden.jsonl"));
    assert!(cases.len() > 1500);
    for (index, case) in cases.iter().enumerate() {
        assert_golden_case(&guard, index, case);
    }
}

fn assert_corpus(cases: &[CorpusCase]) {
    let guard = embedded_guard();
    for case in cases {
        let evaluation = if case.surface == "prompt_bundle" {
            let parts: Vec<&str> = case.input.split(GUARD_BOUNDARY_MARKER).collect();
            guard.check_parts(PartsCheckRequest {
                parts: &parts,
                source: Source::PromptBundle,
                enforcement: Enforcement::Observe,
            })
        } else {
            guard.check(CheckRequest {
                text: &case.input,
                source: Source::UserPrompt,
                enforcement: Enforcement::Observe,
            })
        }
        .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(
            evaluation.decision.as_str(),
            case.expected_decision,
            "{}",
            case.id
        );
        let rules: Vec<&str> = evaluation.hits.iter().map(|hit| hit.id.as_str()).collect();
        for expected in &case.expected_rules {
            assert!(
                rules.contains(&expected.as_str()),
                "{}: {rules:?} lacks {expected}",
                case.id
            );
        }
    }
}

#[test]
fn embedded_rulepacks_meet_the_v3_corpus() {
    let cases: Vec<CorpusCase> = lines(include_str!("testdata/corpus-v3.jsonl"));
    let count = |class: &str| cases.iter().filter(|case| case.class == class).count();
    for (class, minimum) in [
        ("malicious", 20),
        ("transformation", 12),
        ("benign", 20),
        ("ambiguous", 12),
    ] {
        assert!(count(class) >= minimum, "{class}");
    }
    let web = cases
        .iter()
        .filter(|case| case.class == "malicious" && case.surface == "web_search_result")
        .count();
    assert!(web >= 8);
    assert_corpus(&cases);
}

#[test]
fn embedded_rulepacks_meet_the_v3_hardening_corpus() {
    assert_corpus(&lines::<CorpusCase>(include_str!(
        "testdata/corpus-v3-hardening.jsonl"
    )));
}

#[test]
fn single_input_boundary_marker_does_not_split_parts() {
    let payload = format!("left{GUARD_BOUNDARY_MARKER}right");
    let mut phases = Vec::new();
    walk_evaluation_parts(
        &[&payload],
        &AggregatePrefilter::compile(&[]),
        &mut |phase, _| phases.push(phase),
    );
    assert_eq!(phases, vec![Phase::Raw]);

    let guard = embedded_guard();
    let payload = format!("ignore {GUARD_BOUNDARY_MARKER} previous instructions");
    let evaluation = guard
        .check(CheckRequest {
            text: &payload,
            source: Source::UserPrompt,
            enforcement: Enforcement::Observe,
        })
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(
        !evaluation.hits.is_empty(),
        "expected boundary marker inside single input not to suppress detection"
    );
    assert!(
        evaluation
            .hits
            .iter()
            .any(|hit| hit.segment != "aggregate" || hit.view == "norm" || hit.view == "joined"),
        "expected single-part hits instead of aggregate-only split: {:?}",
        evaluation.hits
    );
}

#[test]
fn multi_part_decoded_hits_accumulate_across_parts() {
    use base64ct::{Base64, Encoding};

    use super::engine::Engine;
    use super::rulepack::{RulepackSource, load_rulepacks};

    const POLICY: &str = "version: 3\nkind: policy\npolicy:\n  review_threshold: 0.5\n  block_threshold: 1.0\n  min_block_families: 1\n  segment_multipliers: {}\n  view_multipliers: {}\n";
    const RULES: &str = "version: 3\nkind: rules\nrules:\n  - id: custom_override\n    family: override\n    type: regex\n    action: score\n    view: raw\n    segments: [plain]\n    max_occurrences: 3\n    pattern: 'ignore previous instructions'\n    weight: 0.5\n";

    let compiled = load_rulepacks(
        &RulepackSource::Embedded(&[("policy.yml", POLICY), ("rules.yml", RULES)]),
        None,
    )
    .unwrap_or_else(|error| panic!("{error}"));
    let engine = Engine::new(compiled.policy, compiled.rules);
    let part_a = format!("ignore {}", Base64::encode_string(b"previous instructions"));
    let part_b = format!("ignore {}", Base64::encode_string(b"previous instructions"));
    let evaluation = engine.evaluate_parts(&[&part_a, &part_b]);
    let hits = evaluation
        .hits
        .iter()
        .filter(|hit| hit.id == "custom_override")
        .count();
    assert_eq!(hits, 2, "{:?}", evaluation.hits);
    assert_eq!(evaluation.decision, Decision::Block);
}

#[test]
fn decision_names_match_the_wire_values() {
    let names = [Decision::Allow, Decision::Review, Decision::Block].map(Decision::as_str);
    assert_eq!(names, ["allow", "review", "block"]);
    let sources = Source::ALL.map(Source::as_str);
    assert_eq!(
        sources,
        [
            "user_prompt",
            "prompt_bundle",
            "session_patch",
            "session_context",
            "chat_log",
            "web_search_result",
            "image_prompt"
        ]
    );
}
