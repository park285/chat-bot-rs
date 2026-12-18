use super::super::memtypes::{CanonicalState, Patch};
use super::super::{decode, decode_patch, encode, merge_patch, render_brief};

#[test]
fn memoryv2_merge_trims_padded_status_and_round_trips_canonical_state() {
    let state = CanonicalState::default();
    let patch: Patch = decode_patch(
        r#"{"patch_schema_version":1,"merge_version":1,"upsert_facts":[{"text":"서버는 SQLite를 사용한다","status":" active ","priority":" high ","evidence_turn_ids":[1]}]}"#,
    )
    .expect("decode patch");
    let merged = merge_patch(&state, &patch);
    assert_eq!(merged.facts.len(), 1);
    assert_eq!(merged.facts[0].status, "active");
    assert_eq!(merged.facts[0].priority, "high");

    let brief = render_brief(&merged);
    assert!(brief.contains("서버는 SQLite를 사용한다"), "{brief}");

    let encoded = encode(&merged).expect("encode state");
    let decoded: CanonicalState = decode(&encoded).expect("decode state");
    assert_eq!(decoded.facts.len(), 1);
    assert_eq!(decoded.facts[0].text, "서버는 SQLite를 사용한다");
}
