use serde_json::json;

use super::super::memtypes::{CanonicalState, Item, Patch, StateMeta, Turn};
use super::super::{
    CommitParams, CompactedBatch, ContextError, MAX_EVIDENCE_TURN_IDS, MAX_PATCH_SUMMARY_BYTES,
    MAX_PATCH_TEXT_BYTES, PatchError, SEGMENTS_MAX_LEN, build_existing_index, decode,
    drop_oversized, encode, encode_state, merge_patch, render_brief, validate_patch,
};
use super::turn;

const BRIEF_GOLDEN: &str = include_str!("../testdata/brief_golden.txt");

fn state(value: &serde_json::Value) -> CanonicalState {
    decode(&value.to_string()).unwrap()
}

fn patch(value: &serde_json::Value) -> Patch {
    decode(&value.to_string()).unwrap()
}

fn item(id: &str, text: &str, priority: &str, touched: i64) -> serde_json::Value {
    json!({"id": id, "text": text, "status": "active", "priority": priority, "last_touched_turn_id": touched})
}

type FactView<'a> = (&'a str, &'a str, i64, &'a [i64]);

fn fact_view(fact: &Item) -> FactView<'_> {
    (
        fact.id.as_str(),
        fact.text.as_str(),
        fact.last_touched_turn_id,
        fact.evidence_turn_ids.as_slice(),
    )
}

fn one_turn() -> Vec<Turn> {
    vec![turn(1, 1, 0)]
}

fn versioned(sections: &serde_json::Value) -> Patch {
    let mut value = json!({"patch_schema_version": 1, "merge_version": 1});
    if let (Some(target), Some(extra)) = (value.as_object_mut(), sections.as_object()) {
        target.extend(extra.clone());
    }
    patch(&value)
}

fn entry(extra: &serde_json::Value) -> serde_json::Value {
    let mut value =
        json!({"text": "t", "status": "active", "priority": "normal", "evidence_turn_ids": [1]});
    if let (Some(target), Some(fields)) = (value.as_object_mut(), extra.as_object()) {
        target.extend(fields.clone());
    }
    value
}

#[test]
fn patch_text_fields_are_bounded_by_their_raw_bytes() {
    let long = "x".repeat(MAX_PATCH_TEXT_BYTES + 1);
    let padded = format!("x{}", " ".repeat(MAX_PATCH_TEXT_BYTES));
    let rejected = [
        json!({"segment_summary": format!("s{}", " ".repeat(MAX_PATCH_SUMMARY_BYTES))}),
        json!({"upsert_facts": [entry(&json!({"text": padded}))]}),
    ];
    for sections in rejected {
        let checked = validate_patch(
            &versioned(&sections),
            &CanonicalState::default(),
            &one_turn(),
        );
        assert_eq!(checked, Err(PatchError::Schema), "{sections}");
    }
    let dropped = [
        json!({"set_session_goal": {"text": long, "priority": "normal", "evidence_turn_ids": [1]}}),
        json!({"upsert_decisions": [entry(&json!({"topic": "t", "decision": long}))]}),
        json!({"upsert_decisions": [entry(&json!({"topic": long, "decision": "d"}))]}),
        json!({"upsert_artifacts": [entry(&json!({"kind": long, "value": "v"}))]}),
        json!({"upsert_artifacts": [entry(&json!({"kind": "k", "name": long, "value": "v"}))]}),
        json!({"upsert_artifacts": [entry(&json!({"kind": "k", "value": long}))]}),
    ];
    for sections in dropped {
        let mut patch = versioned(&sections);
        assert_eq!(drop_oversized(&mut patch), 1, "{sections}");
        assert_eq!(patch, versioned(&json!({})), "{sections}");
    }
    let fitting =
        json!({"upsert_facts": [entry(&json!({"text": "x".repeat(MAX_PATCH_TEXT_BYTES)}))]});
    let checked = validate_patch(
        &versioned(&fitting),
        &CanonicalState::default(),
        &one_turn(),
    );
    assert_eq!(checked, Ok(()));
}

#[test]
fn evidence_keeps_only_the_most_recent_turns() {
    let last = i64::try_from(MAX_EVIDENCE_TURN_IDS).unwrap() + 10;
    let mut merged = CanonicalState::default();
    for turn_id in 1..=last {
        let update = versioned(&json!({
            "set_session_goal": {"text": "목표", "priority": "normal", "evidence_turn_ids": [turn_id]},
            "upsert_facts": [entry(&json!({"text": "같은 사실", "evidence_turn_ids": [turn_id]}))],
        }));
        merged = merge_patch(&merged, &update);
    }
    let recent: Vec<i64> = (11..=last).collect();
    let goal = merged.session_goal.as_ref().unwrap();
    assert_eq!(
        (goal.evidence_turn_ids.as_slice(), goal.updated_turn_id),
        (recent.as_slice(), last)
    );
    assert_eq!(
        (
            merged.facts.len(),
            merged.facts[0].evidence_turn_ids.as_slice()
        ),
        (1, recent.as_slice())
    );
}

#[test]
fn merge_updates_existing_entries_and_creates_new_ones() {
    let base = state(&json!({
        "session_goal": {"text": "기존 목표", "priority": "normal", "updated_turn_id": 2, "evidence_turn_ids": [2]},
        "facts": [{"id": "fact_001", "text": "Go 1.26.1 사용", "status": "active", "priority": "normal", "last_touched_turn_id": 2, "evidence_turn_ids": [2]}],
    }));
    let update = patch(&json!({
        "set_session_goal": {"text": "세션 메모리 v2 도입", "priority": "high", "evidence_turn_ids": [5, 3]},
        "upsert_facts": [
            {"target_id": "fact_001", "text": "Go 1.26.1 유지", "status": "active", "priority": "high", "evidence_turn_ids": [4, 3]},
            {"text": "append path에서는 raw를 trim하지 않는다", "status": "active", "priority": "normal", "evidence_turn_ids": [5]},
        ],
        "upsert_decisions": [{"text": "Structured Outputs를 사용한다", "status": "active", "priority": "high", "evidence_turn_ids": [5], "topic": "patch generator", "decision": "Structured Outputs를 사용한다"}],
    }));
    let merged = merge_patch(&base, &update);
    let goal = merged.session_goal.unwrap();
    assert_eq!(
        (
            goal.text.as_str(),
            goal.priority.as_str(),
            goal.updated_turn_id,
            goal.evidence_turn_ids.as_slice()
        ),
        ("세션 메모리 v2 도입", "high", 5, [2, 3, 5].as_slice())
    );
    let facts: Vec<FactView<'_>> = merged.facts.iter().map(fact_view).collect();
    assert_eq!(
        facts,
        [
            ("fact_001", "Go 1.26.1 유지", 4, [2, 3, 4].as_slice()),
            (
                "fact_002",
                "append path에서는 raw를 trim하지 않는다",
                5,
                [5].as_slice()
            ),
        ]
    );
    let decisions: Vec<&str> = merged
        .decisions
        .iter()
        .map(|decision| decision.item.id.as_str())
        .collect();
    assert_eq!(decisions, ["decision_001"]);
}

#[test]
fn padded_enum_values_are_stored_trimmed_so_the_item_stays_active() {
    let base = state(&json!({
        "facts": [{"id": "fact_001", "text": "기존", "status": "active", "priority": "normal", "last_touched_turn_id": 1, "evidence_turn_ids": [1]}],
    }));
    let update = versioned(&json!({
        "set_session_goal": {"text": "목표", "priority": " high ", "evidence_turn_ids": [2]},
        "upsert_facts": [
            {"target_id": "fact_001", "text": "갱신", "status": " active ", "priority": " high\t", "evidence_turn_ids": [2]},
            {"text": "새 항목", "status": "\tactive", "priority": "normal ", "evidence_turn_ids": [2]},
        ],
        "upsert_open_items": [{"text": "열린 일", "status": " active", "priority": "high", "evidence_turn_ids": [2], "owner": " user "}],
    }));
    assert_eq!(validate_patch(&update, &base, &[turn(2, 2, 0)]), Ok(()));
    let merged = merge_patch(&base, &update);
    assert_eq!(
        merged
            .session_goal
            .as_ref()
            .map(|goal| goal.priority.as_str()),
        Some("high")
    );
    let facts: Vec<_> = merged
        .facts
        .iter()
        .map(|fact| {
            (
                fact.id.as_str(),
                fact.status.as_str(),
                fact.priority.as_str(),
            )
        })
        .collect();
    assert_eq!(
        facts,
        vec![
            ("fact_001", "active", "high"),
            ("fact_002", "active", "normal")
        ]
    );
    assert_eq!(merge_patch(&merged, &update).open_items.len(), 1);
    let open = &merged.open_items[0];
    assert_eq!(
        (open.item.status.as_str(), open.owner.as_str()),
        ("active", "user")
    );
}

#[test]
fn merge_assigns_ids_after_max_sequence_and_trims_targets() {
    let base = state(
        &json!({"facts": [item("fact_001", "기존 1", "normal", 0), item("fact_003", "기존 3", "normal", 0)]}),
    );
    let added = merge_patch(
        &base,
        &patch(
            &json!({"upsert_facts": [{"text": "새 팩트", "status": "active", "priority": "normal", "evidence_turn_ids": [7]}]}),
        ),
    );
    assert_eq!(added.facts.len(), 3);
    assert_eq!(added.facts[2].id, "fact_004");

    let single = state(&json!({"facts": [item("fact_001", "기존 팩트", "normal", 0)]}));
    let trimmed = merge_patch(
        &single,
        &patch(
            &json!({"upsert_facts": [{"target_id": " fact_001 ", "text": "수정된 팩트", "status": "active", "priority": "high", "evidence_turn_ids": [2]}]}),
        ),
    );
    assert_eq!(trimmed.facts.len(), 1);
    assert_eq!(trimmed.facts[0].text, "수정된 팩트");
}

#[test]
fn merge_leaves_input_and_prior_results_intact() {
    let base = state(
        &json!({"session_goal": {"text": "원래 목표"}, "facts": [{"id": "fact_001", "text": "원래 사실"}]}),
    );
    let first = merge_patch(
        &base,
        &patch(&json!({
            "set_session_goal": {"text": "바뀐 목표"},
            "upsert_facts": [{"target_id": "fact_001", "text": "덮인 사실"}, {"text": "추가 A"}],
        })),
    );
    assert_eq!(base.facts[0].text, "원래 사실");
    assert_eq!(base.session_goal.as_ref().unwrap().text, "원래 목표");
    let _second = merge_patch(
        &base,
        &patch(&json!({"upsert_facts": [{"text": "추가 B"}]})),
    );
    assert_eq!(first.facts.last().unwrap().text, "추가 A");
}

#[test]
fn validate_rejects_schema_evidence_and_target_violations() {
    let empty = CanonicalState::default();
    assert_eq!(
        validate_patch(&Patch::default(), &empty, &[]),
        Err(PatchError::Schema)
    );
    let unknown_evidence =
        versioned(&json!({"set_session_goal": {"priority": "normal", "evidence_turn_ids": [99]}}));
    assert_eq!(
        validate_patch(&unknown_evidence, &empty, &one_turn()),
        Err(PatchError::Evidence)
    );
    let fact = |target: &str| {
        versioned(
            &json!({"upsert_facts": [{"target_id": target, "text": "새 텍스트", "status": "active", "priority": "normal", "evidence_turn_ids": [1]}]}),
        )
    };
    let facts = state(&json!({"facts": [{"id": "fact_001"}]}));
    assert_eq!(
        validate_patch(&fact("fact_999"), &facts, &one_turn()),
        Err(PatchError::Target)
    );
    let decisions = state(&json!({"decisions": [{"id": "decision_001"}]}));
    assert_eq!(
        validate_patch(&fact("decision_001"), &decisions, &one_turn()),
        Err(PatchError::Target)
    );
    let owner = versioned(
        &json!({"upsert_open_items": [{"text": "후속 작업", "status": "active", "priority": "normal", "evidence_turn_ids": [1], "owner": "nobody"}]}),
    );
    assert_eq!(
        validate_patch(&owner, &empty, &one_turn()),
        Err(PatchError::Schema)
    );
    let no_evidence =
        versioned(&json!({"set_session_goal": {"text": "새 목표", "priority": "normal"}}));
    assert_eq!(
        validate_patch(&no_evidence, &empty, &one_turn()),
        Err(PatchError::Schema)
    );
}

#[test]
fn validate_rejects_semantic_schema_violations() {
    let blank = "   ";
    let fact = |text: &str| json!({"text": text, "status": "active", "priority": "normal", "evidence_turn_ids": [1]});
    let artifact = |kind: &str, value: &str| json!({"upsert_artifacts": [{"text": "아티팩트", "status": "active", "priority": "normal", "evidence_turn_ids": [1], "name": "이름", "kind": kind, "value": value}]});
    let cases = [
        json!({"segment_summary": "a".repeat(6001)}),
        json!({"upsert_facts": vec![fact("x"); 65]}),
        json!({"set_session_goal": {"text": blank, "priority": "normal", "evidence_turn_ids": [1]}}),
        json!({"upsert_decisions": [{"text": "결정", "status": "active", "priority": "normal", "evidence_turn_ids": [1], "topic": "주제", "decision": blank}]}),
        artifact(blank, "값"),
        artifact("kind", blank),
        json!({"upsert_facts": [fact(&"a".repeat(4001))]}),
    ];
    for sections in cases {
        assert_eq!(
            validate_patch(
                &versioned(&sections),
                &CanonicalState::default(),
                &one_turn()
            ),
            Err(PatchError::Schema),
            "{sections}"
        );
    }
}

#[test]
fn brief_matches_the_golden_text() {
    let golden = state(&json!({
        "session_goal": {"text": "세션 메모리를 canonical state + delta patch 구조로 전환한다."},
        "facts": [item("fact_001", "압축 대상 turn은 LTRIM 이후 복구할 수 없다.", "high", 9), item("fact_002", "brief는 모델에게 보이는 유일한 압축 산출물이다.", "normal", 8)],
        "constraints": [item("constraint_001", "append path에서는 raw를 절대 trim하지 않는다.", "high", 9), item("constraint_002", "같은 sid는 single-writer lane에서만 mutate한다.", "normal", 8)],
        "decisions": [
            {"id": "decision_001", "status": "active", "priority": "high", "last_touched_turn_id": 9, "decision": "recent list는 oldest -> newest로 저장한다."},
            {"id": "decision_002", "status": "active", "priority": "normal", "last_touched_turn_id": 8, "decision": "patch generator는 Structured Outputs를 사용한다."},
        ],
        "open_items": [{"id": "open_001", "text": "real Valkey smoke test를 추가한다.", "status": "active", "priority": "normal", "last_touched_turn_id": 7, "owner": "assistant"}],
        "artifacts": [
            {"id": "artifact_001", "status": "active", "priority": "high", "last_touched_turn_id": 9, "name": "SESSION_MEMORY_SOFT_BUDGET_RATIO", "kind": "config", "value": "0.55"},
            {"id": "artifact_002", "status": "active", "priority": "normal", "last_touched_turn_id": 8, "name": "chatbot:session:{sid}:recent", "kind": "key", "value": "oldest->newest raw turns"},
        ],
    }));
    assert_eq!(render_brief(&golden), BRIEF_GOLDEN.trim());
}

#[test]
fn brief_renders_active_facts_by_rank() {
    let facts = state(&json!({
        "session_goal": {"text": "세션 메모리 브리프에 사실을 노출한다."},
        "facts": [
            item("fact_001", "런타임 Go 버전은 1.26.6이다.", "normal", 8),
            item("fact_002", "배포 대상은 chatbotrs 컨테이너다.", "high", 5),
            {"id": "fact_003", "text": "런타임 Go 버전은 1.25다.", "status": "superseded", "priority": "high", "last_touched_turn_id": 9},
        ],
        "constraints": [item("constraint_001", "append path에서는 raw를 절대 trim하지 않는다.", "high", 9)],
    }));
    let want = [
        "[세션 목표]",
        "- 세션 메모리 브리프에 사실을 노출한다.",
        "",
        "[확인된 사실]",
        "- 배포 대상은 chatbotrs 컨테이너다.",
        "- 런타임 Go 버전은 1.26.6이다.",
        "",
        "[활성 제약]",
        "- append path에서는 raw를 절대 trim하지 않는다.",
    ]
    .join("\n");
    assert_eq!(render_brief(&facts), want);
}

#[test]
fn existing_index_uses_normalized_keys() {
    let indexed = state(&json!({
        "facts": [{"id": "fact_001", "text": " Go   1.26.1 사용 "}],
        "decisions": [{"id": "decision_001", "topic": "Patch Generator", "decision": "Structured Outputs"}],
        "open_items": [{"id": "open_001", "text": " smoke test 추가 ", "owner": "assistant"}],
    }));
    let index = build_existing_index(&indexed);
    assert_eq!(index.facts[0].key, "go 1.26.1 사용");
    assert_eq!(index.decisions[0].key, "patch generator|structured outputs");
    assert_eq!(index.open_items[0].key, "assistant|smoke test 추가");
}

static EMPTY_STATE: CanonicalState = CanonicalState {
    schema_version: 0,
    session_goal: None,
    facts: Vec::new(),
    constraints: Vec::new(),
    decisions: Vec::new(),
    open_items: Vec::new(),
    artifacts: Vec::new(),
};

fn batch<'a>(prefix: &'a [Turn], patch: &'a Patch, meta: &'a StateMeta) -> CompactedBatch<'a> {
    CompactedBatch {
        sid: "sid",
        state_meta: meta,
        prefix,
        replay: 42,
        patch,
        next_state: &EMPTY_STATE,
        ttl_seconds: 120,
    }
}

fn expected_params(prefix: &[Turn], summary: &Patch) -> CommitParams {
    let (new_state_json, state_hash) = encode_state(&EMPTY_STATE).unwrap();
    CommitParams {
        sid: "sid".to_owned(),
        new_state_json,
        state_hash,
        next_summary_version: 5,
        next_segment_seq: 10,
        batch_turns: 6,
        batch_exchanges: 3,
        compacted_replay_tokens: 42,
        expected_first_raw_json: encode(&prefix[0]).unwrap(),
        expected_last_raw_json: encode(&prefix[5]).unwrap(),
        from_turn_id: 3,
        to_turn_id: 8,
        from_exchange_id: 2,
        to_exchange_id: 5,
        patch_json: encode(summary).unwrap(),
        segment_summary: "seg".to_owned(),
        ttl_seconds: 120,
        segments_max_len: SEGMENTS_MAX_LEN,
    }
}

#[test]
fn commit_params_count_consecutive_exchange_groups_and_carry_the_batch() {
    let prefix = [(3, 2), (4, 2), (5, 3), (6, 3), (7, 5), (8, 5)]
        .map(|(id, exchange)| turn(id, exchange, 1));
    let summary =
        patch(&json!({"patch_schema_version": 1, "merge_version": 1, "segment_summary": "seg"}));
    let meta = StateMeta {
        summary_version: 4,
        segment_seq: 9,
        ..StateMeta::default()
    };
    let params = CommitParams::compacted(&batch(&prefix, &summary, &meta));
    assert_eq!(params, Ok(expected_params(&prefix, &summary)));
    let empty = CommitParams::compacted(&batch(&[], &summary, &meta));
    assert_eq!(empty, Err(ContextError::RecentTooShort));
}
