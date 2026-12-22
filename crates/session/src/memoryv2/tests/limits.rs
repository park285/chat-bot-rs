use std::time::{Duration, Instant};

use serde_json::error::Category;

use super::super::memtypes::{CanonicalState, Patch};
use super::super::{
    MAX_PATCH_ITEMS_PER_SECTION, MAX_PATCH_JSON_DEPTH, MAX_PATCH_OUTPUT_BYTES, PatchDecodeError,
    PrunePolicy, decode, decode_patch, estimate_tokens, merge_patch, normalize_key, prune_state,
    render_brief, validate_patch,
};
use super::{StubGenerator, turn};
use crate::memoryv2::{PATCH_DEVELOPER_PROMPT, PatchGenerationError, PatchGenerator};

const WORST_CASE_BUDGET: Duration = Duration::from_secs(5);
const OUTPUT_SCAN_BUDGET: Duration = Duration::from_secs(15);

fn within<T>(budget: Duration, work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let value = work();
    assert!(started.elapsed() < budget, "{:?}", started.elapsed());
    value
}

fn bounded<T>(work: impl FnOnce() -> T) -> T {
    within(WORST_CASE_BUDGET, work)
}

#[test]
fn patch_output_size_and_depth_are_capped_before_parsing() {
    let oversized = " ".repeat(MAX_PATCH_OUTPUT_BYTES + 1);
    assert!(matches!(
        decode_patch(&oversized),
        Err(PatchDecodeError::TooLarge { bytes }) if bytes == MAX_PATCH_OUTPUT_BYTES + 1
    ));
    let deep = format!(
        "{}{}",
        "[".repeat(MAX_PATCH_JSON_DEPTH + 1),
        "]".repeat(MAX_PATCH_JSON_DEPTH + 1)
    );
    assert!(matches!(
        decode_patch(&deep),
        Err(PatchDecodeError::TooDeep)
    ));
    let nested_strings = format!(r#"{{"segment_summary":"{}"}}"#, "[[[[[[[[[[".repeat(10));
    assert!(decode_patch(&nested_strings).is_ok());
}

#[test]
fn patch_decode_errors_do_not_carry_model_output() {
    let sentinel = "INVALID_PATCH_CONTENT_SENTINEL";
    for raw in [
        format!(r#"{{"patch_schema_version":"{sentinel}"}}"#),
        format!(r#"{{"upsert_facts":[{{"evidence_turn_ids":["{sentinel}"]}}]}}"#),
        format!(r#"{{"{sentinel}":1,"{sentinel}":2}}"#),
        format!(r#"{{"upsert_facts":[{{"{sentinel}":1,"{sentinel}":2}}]}}"#),
    ] {
        let error = decode_patch(&raw).unwrap_err();
        assert!(!error.to_string().contains(sentinel), "{error}");
        assert!(!format!("{error:?}").contains(sentinel));
    }
}

#[test]
fn patch_decode_errors_locate_wrong_field_types_and_malformed_json() {
    for (raw, category, line) in [
        ("{\n\"patch_schema_version\":\"x\"\n}", Category::Data, 2),
        (
            "{\n\"upsert_facts\":[\n{\"evidence_turn_ids\":[\"x\"]}\n]\n}",
            Category::Data,
            3,
        ),
        ("{\n\"segment_summary\":x\n}", Category::Syntax, 2),
        ("{\n\"segment_summary\":", Category::Eof, 2),
    ] {
        let error = decode_patch(raw).unwrap_err();
        assert!(
            matches!(
                error,
                PatchDecodeError::Json { category: found, line: at, column }
                    if found == category && at == line && column > 0
            ),
            "{raw}: {error}"
        );
    }
}

#[test]
fn worst_case_patch_inputs_finish_within_budget() {
    let opening = r#"{"upsert_facts":[{"evidence_turn_ids":["#;
    let mut wide = String::from(opening);
    while wide.len() < MAX_PATCH_OUTPUT_BYTES - 16 {
        wide.push_str("1,");
    }
    wide.push_str("1]}]}");
    let patch = bounded(|| decode_patch(&wide)).unwrap();
    assert!(patch.upsert_facts[0].evidence_turn_ids.len() > 400_000);
    let deep = "[".repeat(MAX_PATCH_OUTPUT_BYTES);
    assert!(bounded(|| decode_patch(&deep)).is_err());
    let escaped = format!(r#"{{"segment_summary":"{}"}}"#, r"\u00e9".repeat(170_000));
    assert!(bounded(|| decode_patch(&escaped)).is_ok());
}

#[test]
fn worst_case_merge_and_render_finish_within_budget() {
    let text = "가 ".repeat(900);
    let facts: Vec<serde_json::Value> = (1..=64)
        .map(|n| serde_json::json!({"text": format!("{text}{n}"), "status": "active", "priority": "normal", "evidence_turn_ids": (1..=200).collect::<Vec<i64>>()}))
        .collect();
    let raw = serde_json::json!({
        "patch_schema_version": 1, "merge_version": 1,
        "upsert_facts": facts, "upsert_constraints": facts,
        "segment_summary": "s",
    })
    .to_string();
    let patch: Patch = bounded(|| decode_patch(&raw)).unwrap();
    let turns: Vec<_> = (1..=200).map(|id| turn(id, (id + 1) / 2, 0)).collect();
    let mut state = CanonicalState::default();
    for _ in 0..3 {
        assert!(validate_patch(&patch, &state, &turns).is_ok());
        state = bounded(|| merge_patch(&state, &patch));
        bounded(|| prune_state(&mut state, PrunePolicy::default()));
    }
    let brief = bounded(|| render_brief(&state));
    assert_ne!(brief, "");
    let stored = serde_json::to_string(&state).unwrap();
    let reread: CanonicalState = bounded(|| decode(&stored)).unwrap();
    assert_eq!(reread, state);
    let spaces = " \u{a0}\u{3000}x".repeat(250_000);
    assert_ne!(bounded(|| normalize_key(&spaces)), "");
    assert!(bounded(|| estimate_tokens(&spaces)) > 0);
}

fn near_misses_of_the_instructions(bytes: usize) -> String {
    let chars: Vec<char> = PATCH_DEVELOPER_PROMPT.chars().collect();
    let mut unit = String::new();
    for start in (0..chars.len().saturating_sub(24)).step_by(9).cycle() {
        if unit.len() >= bytes {
            break;
        }
        let mut piece = chars[start..start + 24].to_vec();
        piece[12] = if piece[12] == 'x' { 'y' } else { 'x' };
        unit.extend(piece);
        unit.push(' ');
    }
    unit
}

fn instruction_echo_patch() -> String {
    let fact_bytes = MAX_PATCH_OUTPUT_BYTES / MAX_PATCH_ITEMS_PER_SECTION * 9 / 10;
    let text = serde_json::to_string(&near_misses_of_the_instructions(fact_bytes)).unwrap();
    let fact = format!(
        r#"{{"text":{text},"status":"active","priority":"normal","evidence_turn_ids":[1]}}"#
    );
    let facts = vec![fact; MAX_PATCH_ITEMS_PER_SECTION].join(",");
    format!(r#"{{"patch_schema_version":1,"merge_version":1,"upsert_facts":[{facts}]}}"#)
}

#[test]
fn worst_case_patch_output_parse_finishes_within_budget() {
    let generator = PatchGenerator::new(
        std::sync::Arc::new(StubGenerator::default()),
        "m".to_owned(),
        Duration::from_secs(1),
    )
    .unwrap();
    let output = instruction_echo_patch();
    assert!(output.len() > MAX_PATCH_OUTPUT_BYTES - (128 << 10));
    assert!(output.len() <= MAX_PATCH_OUTPUT_BYTES);
    assert!(matches!(
        within(OUTPUT_SCAN_BUDGET, || generator.parse(&output)),
        Err(PatchGenerationError::Restricted)
    ));
}
