use chatbot_guard::promptguard::Source;
use chatbot_platform::digest::log_ref;
use chatbot_provider::ai::{Role, provider_status};
use serde_json::error::Category;

use super::super::memoryv2::memtypes::{Patch, PatchArtifact, PatchItem, Snapshot};
use super::super::memoryv2::{
    ContextError, MAX_PATCH_TEXT_BYTES, OMITTED_CHAT_CONTENT, PATCH_OPERATION, PatchDecodeError,
    PatchError, STATUS_ACTIVE, TriggerDecision, encode,
};
use super::super::{CompactError, PreGeneration, StoreError};
use super::fakes::{MODEL, Script, Seed, Setup, StoreFixture, TestGuard, padded, windows};
use crate::prompt::MAX_RENDERED_BYTES;
use chatbot_state::testsupport::logs::Logs;

fn fact(text: &str, priority: &str, evidence: i64) -> PatchItem {
    PatchItem {
        text: text.to_owned(),
        status: STATUS_ACTIVE.to_owned(),
        priority: priority.to_owned(),
        evidence_turn_ids: vec![evidence],
        ..PatchItem::default()
    }
}

fn patch_json(summary: &str, facts: Vec<PatchItem>) -> String {
    let patch = Patch {
        patch_schema_version: 1,
        merge_version: 1,
        segment_summary: summary.to_owned(),
        upsert_facts: facts,
        ..Patch::default()
    };
    encode(&patch).expect("encode patch")
}

async fn seeded(setup: Setup, sid: &str, input_tokens: i64) -> StoreFixture {
    let fixture = StoreFixture::open(setup).await;
    fixture.seed(sid, input_tokens).await;
    fixture.seed(sid, input_tokens).await;
    fixture
}

async fn compact(fixture: &StoreFixture, sid: &str) -> Result<bool, CompactError> {
    fixture
        .store
        .shared
        .maybe_compact(sid, StoreFixture::deadline())
        .await
}

fn unchanged(before: &Snapshot, after: &Snapshot) -> bool {
    before.recent == after.recent && before.state == after.state
}

#[tokio::test]
async fn history_below_the_trigger_is_not_compacted() {
    let fixture = seeded(Setup::compacting(), "sid-skip", 5000).await;
    assert!(matches!(compact(&fixture, "sid-skip").await, Ok(false)));
    assert_eq!(fixture.generator.calls(), 0);
    fixture.close().await;
}

#[tokio::test]
async fn history_above_the_trigger_is_compacted_with_the_request_contract() {
    let fixture = seeded(Setup::compacting(), "sid-compact", 13_000).await;
    let started = tokio::time::Instant::now();
    let distant = started + std::time::Duration::from_mins(1);
    let shared = &fixture.store.shared;
    assert!(matches!(
        shared.maybe_compact("sid-compact", distant).await,
        Ok(true)
    ));
    let seen = fixture.generator.seen();
    let first = seen.first().expect("patch generation request");
    assert_eq!(first.operation.as_deref(), Some(PATCH_OPERATION));
    assert_eq!(first.request.model.as_deref(), Some(MODEL));
    let roles: Vec<Role> = first.request.messages.iter().map(|m| m.role).collect();
    assert_eq!(roles, [Role::System, Role::Developer, Role::User]);
    assert!(first.deadline <= tokio::time::Instant::now() + std::time::Duration::from_secs(5));
    assert!(first.deadline > started);
    let after = fixture.snapshot("sid-compact").await;
    let next = after
        .recent
        .first()
        .map_or(after.recent_meta.turn_seq + 1, |turn| turn.turn_id);
    assert_eq!(after.state_meta.last_compacted_turn_id + 1, next);
    assert!(after.state_meta.summary_version >= 1);
    fixture.close().await;
}

#[tokio::test]
async fn guard_outage_keeps_the_source_turns_and_skips_generation() {
    let setup = Setup {
        guard: TestGuard::unavailable(),
        ..Setup::compacting()
    };
    let fixture = seeded(setup, "sid-guard", 13_000).await;
    let before = fixture.snapshot("sid-guard").await;
    assert!(matches!(
        compact(&fixture, "sid-guard").await,
        Err(CompactError::GuardUnavailable)
    ));
    assert_eq!(fixture.generator.calls(), 0);
    assert!(unchanged(&before, &fixture.snapshot("sid-guard").await));
    fixture.close().await;
}

#[tokio::test]
async fn a_prefix_over_the_render_cap_is_compacted_without_its_largest_content() {
    let (logs, _capture) = Logs::capture();
    let fixture = StoreFixture::open(Setup::compacting()).await;
    let sid = "sid-oversized";
    let escaped_over_cap = "\"".repeat(MAX_RENDERED_BYTES / 2 + 1);
    for (prompt, answer) in [
        ("first question", escaped_over_cap.as_str()),
        ("second question", "short answer"),
    ] {
        let seed = Seed {
            sid,
            prompt,
            answer,
            input_tokens: 13_000,
        };
        fixture.seed_with(&seed).await;
    }
    let render_budget = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    assert!(matches!(
        fixture.store.shared.maybe_compact(sid, render_budget).await,
        Ok(true)
    ));
    let user = &fixture.generator.seen()[0].request.messages[2].content;
    assert!(user.len() <= MAX_RENDERED_BYTES);
    assert!(user.contains(OMITTED_CHAT_CONTENT) && user.contains("first question"));
    let oversized = logs.lines("session_memoryv2_chat_content_oversized");
    let count = oversized[0].fields.get("oversized_messages");
    assert_eq!(count.map(String::as_str), Some("1"));
    let after = fixture.snapshot(sid).await;
    let next = after
        .recent
        .first()
        .map_or(after.recent_meta.turn_seq + 1, |turn| turn.turn_id);
    assert!(after.state_meta.last_compacted_turn_id >= 2);
    assert_eq!(after.state_meta.last_compacted_turn_id + 1, next);
    assert_eq!(after.recent_meta.turn_seq, 4);
    fixture.close().await;
}

#[tokio::test]
async fn rejected_chat_content_never_reaches_the_generator_or_the_logs() {
    const SENTINEL: &str = "CHAT_LOG_SENTINEL";
    let (logs, _guard) = Logs::capture();
    let setup = Setup {
        guard: TestGuard::blocking(SENTINEL),
        ..Setup::compacting()
    };
    let fixture = StoreFixture::open(setup).await;
    let sid = "sid-chat-sanitize";
    for prompt in [SENTINEL, "safe question"] {
        let seed = Seed {
            sid,
            prompt,
            answer: "safe answer",
            input_tokens: 13_000,
        };
        fixture.seed_with(&seed).await;
    }
    assert!(matches!(compact(&fixture, sid).await, Ok(true)));
    let request = &fixture.generator.seen()[0].request;
    let user = &request.messages[2].content;
    assert!(!user.contains(SENTINEL) && user.contains(OMITTED_CHAT_CONTENT));
    let omitted = logs.lines("session_memoryv2_chat_content_omitted");
    assert_eq!(
        omitted[0]
            .fields
            .get("rejected_messages")
            .map(String::as_str),
        Some("1")
    );
    logs.assert_absent(&[SENTINEL]);
    let checks = fixture.guard.checks();
    let screened = checks
        .iter()
        .any(|(text, source)| *source == Source::ChatLog && text.contains(SENTINEL));
    assert!(screened);
    fixture.close().await;
}

#[tokio::test]
async fn only_guard_approved_patch_items_are_persisted() {
    const SENTINEL: &str = "PATCH_SENTINEL";
    let (logs, _guard) = Logs::capture();
    let setup = Setup {
        guard: TestGuard::blocking(SENTINEL),
        ..Setup::compacting()
    };
    let fixture = seeded(setup, "sid-patch-filter", 13_000).await;
    let evidence = fixture.snapshot("sid-patch-filter").await.recent[0].turn_id;
    let facts = vec![
        fact("safe fact", "normal", evidence),
        fact(SENTINEL, "normal", evidence),
    ];
    fixture.generator.reply(&patch_json("safe summary", facts));
    assert!(matches!(
        compact(&fixture, "sid-patch-filter").await,
        Ok(true)
    ));
    let state = fixture.snapshot("sid-patch-filter").await.state;
    let texts: Vec<&str> = state.facts.iter().map(|item| item.text.as_str()).collect();
    assert_eq!(texts, ["safe fact"]);
    let omitted = logs.lines("session_memoryv2_patch_content_omitted");
    assert_eq!(
        omitted[0].fields.get("rejected_items").map(String::as_str),
        Some("1")
    );
    logs.assert_absent(&[SENTINEL]);
    fixture.close().await;
}

#[tokio::test]
async fn invalid_patch_errors_do_not_echo_model_output() {
    const SENTINEL: &str = "INVALID_PATCH_SENTINEL";
    let (logs, _guard) = Logs::capture();
    let fixture = seeded(Setup::compacting(), "sid-invalid", 13_000).await;
    let evidence = fixture.snapshot("sid-invalid").await.recent[0].turn_id;
    fixture.generator.reply(&patch_json(
        "summary",
        vec![fact("fact", SENTINEL, evidence)],
    ));
    let failed = compact(&fixture, "sid-invalid").await;
    assert!(
        matches!(failed, Err(CompactError::Invalid(PatchError::Schema))),
        "{failed:?}"
    );
    fixture.generator.reply(&format!("{SENTINEL} not json"));
    let undecodable = compact(&fixture, "sid-invalid").await;
    assert!(
        matches!(
            undecodable,
            Err(CompactError::Decode(PatchDecodeError::Json {
                category: Category::Syntax,
                ..
            }))
        ),
        "{undecodable:?}"
    );
    for error in [failed, undecodable] {
        let shown = error.map_or_else(|error| format!("{error:?} {error}"), |_| String::new());
        assert!(!shown.contains(SENTINEL));
    }
    logs.assert_absent(&[SENTINEL]);
    fixture.close().await;
}

#[tokio::test]
async fn background_decode_failures_log_their_bounded_cause() {
    const SENTINEL: &str = "UNDECODABLE_PATCH_SENTINEL";
    let (logs, _guard) = Logs::capture();
    let fixture = seeded(Setup::compacting(), "sid-undecodable", 13_000).await;
    fixture.generator.reply(&format!("{SENTINEL} not json"));
    assert_eq!(fixture.append("sid-undecodable", "질문").await, Ok(()));
    fixture.idle("sid-undecodable").await;
    let error = logs.field("session_memoryv2_compact_failed", "error");
    assert!(
        error.contains("decode memoryv2 patch output failed") && error.contains("Syntax"),
        "{error}"
    );
    logs.assert_absent(&[SENTINEL]);
    fixture.close().await;
}

fn oversized_artifact(evidence: i64) -> PatchArtifact {
    PatchArtifact {
        item: fact("긴 코드 조각", "normal", evidence),
        name: "snippet".to_owned(),
        kind: "code".to_owned(),
        value: "가".repeat(MAX_PATCH_TEXT_BYTES / 3 + 1),
    }
}

#[tokio::test]
async fn oversized_upserts_are_dropped_and_the_rest_of_the_patch_is_committed() {
    let (logs, _guard) = Logs::capture();
    let fixture = seeded(Setup::compacting(), "sid-oversized-field", 13_000).await;
    let evidence = fixture.snapshot("sid-oversized-field").await.recent[0].turn_id;
    let patch = Patch {
        patch_schema_version: 1,
        merge_version: 1,
        segment_summary: "summary".to_owned(),
        upsert_facts: vec![fact("남길 사실", "normal", evidence)],
        upsert_artifacts: vec![oversized_artifact(evidence)],
        ..Patch::default()
    };
    fixture
        .generator
        .reply(&encode(&patch).expect("encode patch"));
    assert!(matches!(
        compact(&fixture, "sid-oversized-field").await,
        Ok(true)
    ));
    let state = fixture.snapshot("sid-oversized-field").await.state;
    let facts: Vec<&str> = state.facts.iter().map(|item| item.text.as_str()).collect();
    assert_eq!(
        (facts.as_slice(), state.artifacts.len()),
        (["남길 사실"].as_slice(), 0)
    );
    let omitted = logs.lines("session_memoryv2_patch_content_omitted");
    assert_eq!(
        omitted[0].fields.get("oversized_items").map(String::as_str),
        Some("1")
    );
    fixture.close().await;
}

#[tokio::test]
async fn patch_whose_only_upsert_is_oversized_still_compacts() {
    let fixture = seeded(Setup::compacting(), "sid-oversized-only", 13_000).await;
    let evidence = fixture.snapshot("sid-oversized-only").await.recent[0].turn_id;
    let patch = Patch {
        patch_schema_version: 1,
        merge_version: 1,
        segment_summary: "summary".to_owned(),
        upsert_artifacts: vec![oversized_artifact(evidence)],
        ..Patch::default()
    };
    fixture
        .generator
        .reply(&encode(&patch).expect("encode patch"));
    assert!(matches!(
        compact(&fixture, "sid-oversized-only").await,
        Ok(true)
    ));
    let state = fixture.snapshot("sid-oversized-only").await.state;
    assert_eq!(state.artifacts.len(), 0);
    fixture.close().await;
}

#[tokio::test]
async fn fully_omitted_patches_keep_the_stored_session() {
    const ITEM: &str = "PATCH_ITEM_SENTINEL";
    for blocked in [ITEM, "\"merge_version\""] {
        let setup = Setup {
            guard: TestGuard::blocking(blocked),
            ..Setup::compacting()
        };
        let fixture = seeded(setup, "sid-omitted", 13_000).await;
        let before = fixture.snapshot("sid-omitted").await;
        let facts = vec![fact(
            &format!("{ITEM} fact"),
            "normal",
            before.recent[0].turn_id,
        )];
        fixture
            .generator
            .reply(&patch_json(&format!("{ITEM} summary"), facts));
        let omitted = compact(&fixture, "sid-omitted").await;
        assert!(
            matches!(omitted, Err(CompactError::FullyOmitted)),
            "{blocked}: {omitted:?}"
        );
        assert!(unchanged(&before, &fixture.snapshot("sid-omitted").await));
        fixture.close().await;
    }
}

#[tokio::test]
async fn fallback_window_logs_carry_only_a_session_reference() {
    const SID: &str = "01JQZ0R8V5N2QX8T4WYK3ZB7HD";
    let (logs, _guard) = Logs::capture();
    let fixture = StoreFixture::open(Setup::default()).await;
    let decision = TriggerDecision {
        used_fallback_window: true,
        model: "gpt-test".to_owned(),
        context_window: 8,
        projected_next_input: 9,
        ..TriggerDecision::default()
    };
    let shared = &fixture.store.shared;
    assert!(matches!(
        shared
            .compact_with(
                crate::store::CompactionTarget {
                    sid: SID,
                    revision: None
                },
                &decision,
                StoreFixture::deadline()
            )
            .await,
        Ok(false)
    ));
    let lines = logs.lines("session_memoryv2_context_window_fallback");
    assert!(!lines.is_empty(), "{:?}", logs.messages());
    let reference = lines[0].fields.get("sid_ref").cloned().unwrap_or_default();
    assert_eq!((reference.len(), reference), (16, log_ref(SID)));
    logs.assert_absent(&[SID]);
    fixture.close().await;
}

#[tokio::test]
async fn failed_generation_and_restricted_output_leave_the_session_untouched() {
    let fixture = seeded(Setup::compacting(), "sid-failure", 13_000).await;
    let before = fixture.snapshot("sid-failure").await;
    fixture.generator.script(Script {
        failing: 1,
        ..Script::default()
    });
    assert!(matches!(
        compact(&fixture, "sid-failure").await,
        Err(CompactError::Provider(_))
    ));
    fixture
        .generator
        .reply(&padded(super::super::memoryv2::PATCH_SYSTEM_PROMPT));
    assert!(matches!(
        compact(&fixture, "sid-failure").await,
        Err(CompactError::Restricted)
    ));
    assert!(unchanged(&before, &fixture.snapshot("sid-failure").await));
    fixture.close().await;
}

#[tokio::test]
async fn background_provider_failures_log_their_status_without_partial_output() {
    const SENTINEL: &str = "PARTIAL_PATCH_SENTINEL";
    let (logs, _guard) = Logs::capture();
    let fixture = seeded(Setup::compacting(), "sid-background", 13_000).await;
    fixture.generator.reply(SENTINEL);
    fixture.generator.script(Script {
        failing: 1,
        ..Script::default()
    });
    assert_eq!(fixture.append("sid-background", "질문").await, Ok(()));
    fixture.idle("sid-background").await;
    let error = logs.field("session_memoryv2_compact_failed", "error");
    assert!(
        error.contains("generate memoryv2 patch failed") && error.contains("status 429"),
        "{error}"
    );
    logs.assert_absent(&[SENTINEL]);
    fixture.close().await;
}

const fn pre<'a>(
    sid: &'a str,
    model: &'a str,
    input_tokens: i64,
    require_budget: bool,
) -> PreGeneration<'a> {
    PreGeneration {
        revision: None,
        session_id: sid,
        model,
        input_tokens,
        require_budget,
    }
}

fn overridden(model: &str, window: u64) -> Setup {
    if window == 0 {
        return Setup::default();
    }
    Setup {
        windows: windows(&[(model, window)], None),
        ..Setup::default()
    }
}

#[tokio::test]
async fn current_input_above_the_budget_compacts_before_generation() {
    let fixture = seeded(Setup::compacting(), "sid-pre", 1000).await;
    let request = pre("sid-pre", MODEL, 13_000, false);
    assert!(matches!(
        fixture.store.compact_before_generation(request).await,
        Ok(true)
    ));
    assert!(fixture.generator.calls() > 0);
    fixture.close().await;
}

#[tokio::test]
async fn failed_compaction_before_generation_keeps_the_provider_status() {
    let fixture = seeded(Setup::compacting(), "sid-pre-status", 1000).await;
    fixture.generator.script(Script {
        failing: 1,
        ..Script::default()
    });
    let request = pre("sid-pre-status", MODEL, 13_000, false);
    let failed = fixture
        .store
        .compact_before_generation(request)
        .await
        .expect_err("failed compaction");
    assert_eq!(
        provider_status(&failed).map(|status| status.status),
        Some(429),
        "{failed}"
    );
    fixture.close().await;
}

#[tokio::test]
async fn argon_still_compacts_history_below_its_provider_limit() {
    let fixture = seeded(Setup::compacting(), "argon-history", 1000).await;
    let request = pre("argon-history", "gemini-4-argon", 200_000, true);
    assert!(matches!(
        fixture.store.compact_before_generation(request).await,
        Ok(true)
    ));
    assert!(fixture.generator.calls() > 0);
    fixture.close().await;
}

#[tokio::test]
async fn emergency_input_without_a_prefix_fails() {
    let fixture = StoreFixture::open(Setup::default()).await;
    let request = pre("sid-no-prefix", MODEL, 15_000, false);
    let failed = fixture.store.compact_before_generation(request).await;
    assert!(
        matches!(
            failed,
            Err(StoreError::InputBudgetExceeded {
                input_tokens: 15_000,
                ..
            })
        ),
        "{failed:?}"
    );
    fixture.close().await;
}

#[tokio::test]
async fn waiting_for_an_in_flight_compaction_times_out() {
    let mut setup = Setup::default();
    setup.compaction.job_timeout = std::time::Duration::from_millis(30);
    let fixture = StoreFixture::open(setup).await;
    assert!(matches!(fixture.store.shared.occupy("busy"), Ok(true)));
    let request = pre("busy", MODEL, 13_000, false);
    let waited = fixture.store.compact_before_generation(request).await;
    assert!(
        matches!(waited, Err(StoreError::StartTimeout)),
        "{waited:?}"
    );
    assert_eq!(fixture.store.shared.claimed("busy"), (true, false));
    fixture.close().await;
}

#[tokio::test]
async fn required_budget_rejects_an_unresolved_provider_model() {
    const MODEL_PATH: &str = "publishers/google/models/gemini-4-argon";
    let setup = Setup {
        windows: windows(&[], None),
        ..Setup::default()
    };
    let fixture = StoreFixture::open(setup).await;
    let store = &fixture.store;
    let unresolved = store
        .compact_before_generation(pre("video-budget", MODEL_PATH, 999_999, true))
        .await;
    assert!(
        matches!(unresolved, Err(StoreError::NoContextWindow)),
        "{unresolved:?}"
    );
    let text = store
        .compact_before_generation(pre("text-budget", MODEL_PATH, 999_999, false))
        .await;
    assert!(matches!((text, fixture.generator.calls()), (Ok(false), 0)));
    fixture.close().await;
    let setup = Setup {
        windows: windows(&[(MODEL_PATH, 272_000)], None),
        ..Setup::default()
    };
    let fixture = StoreFixture::open(setup).await;
    let store = &fixture.store;
    let exceeded = store
        .compact_before_generation(pre("video-budget", MODEL_PATH, 999_999, true))
        .await;
    assert!(
        matches!(exceeded, Err(StoreError::InputBudgetExceeded { .. })),
        "{exceeded:?}"
    );
    let admitted = store
        .compact_before_generation(pre("video-budget", MODEL_PATH, 200_000, true))
        .await;
    assert!(matches!(admitted, Ok(false)), "{admitted:?}");
    fixture.close().await;
}

#[tokio::test]
async fn gemini4_admission_keeps_a_separate_compaction_budget() {
    for (model, reserved) in [
        ("gemini-4-argon", 1_030_480),
        ("gemini-4-carbon", 964_944),
        ("gemini-4-neon", 964_944),
    ] {
        let cases = [
            (634_830, true, 0, false),
            (634_830, false, 0, false),
            (reserved - 1, true, 0, false),
            (reserved, true, 0, true),
            (1_048_577, true, 0, true),
            (634_830, true, 272_000, true),
        ];
        for (input_tokens, require_budget, window, want_error) in cases {
            let fixture = StoreFixture::open(overridden(model, window)).await;
            let request = pre("gemini4-admission", model, input_tokens, require_budget);
            let admitted = fixture.store.compact_before_generation(request).await;
            let observed = (
                admitted.is_err(),
                admitted.unwrap_or(false),
                fixture.generator.calls(),
            );
            assert_eq!(
                observed,
                (want_error, false, 0),
                "{model} {input_tokens} {require_budget} {window}"
            );
            fixture.close().await;
        }
    }
}

#[tokio::test]
async fn required_budget_rejects_uncompactable_overflow_history() {
    let mut setup = Setup::default();
    setup.policy.compact_min_replay_tokens = 10_000;
    let fixture = StoreFixture::open(setup).await;
    let sid = "video-overflow-budget";
    fixture.seed_owner(sid).await;
    let mut appended = 0;
    while !fixture.snapshot(sid).await.recent_meta.overflow_flag {
        fixture.seed_small(sid, "gemini-4-argon").await;
        appended += 1;
        assert!(appended < 1000, "append did not establish overflow");
    }
    let request = pre(sid, "gemini-4-argon", 1_048_577, true);
    let rejected = fixture.store.compact_before_generation(request).await;
    assert!(
        matches!(rejected, Err(StoreError::InputBudgetExceeded { .. })),
        "{rejected:?}"
    );
    assert_eq!(fixture.generator.calls(), 0);
    fixture.close().await;
}

#[tokio::test]
async fn input_admission_limit_matches_the_pre_generation_rejection() {
    for window in [0, 272_000] {
        let fixture = StoreFixture::open(overridden("gemini-4-argon", window)).await;
        let limit = fixture.store.input_admission_limit("gemini-4-argon");
        assert!(limit > 0);
        let below = fixture
            .store
            .compact_before_generation(pre("admission-below", "gemini-4-argon", limit - 1, true))
            .await;
        let at = fixture
            .store
            .compact_before_generation(pre("admission-at", "gemini-4-argon", limit, true))
            .await;
        assert_eq!((below.is_ok(), at.is_err()), (true, true), "{window}");
        fixture.close().await;
    }
}

#[tokio::test]
async fn storage_failures_surface_without_content() {
    let fixture = seeded(Setup::compacting(), "sid-storage", 13_000).await;
    fixture
        .exec("UPDATE session_context_parts SET body='not-json' WHERE session_id=?1 AND part='recent_meta'", vec![chatbot_state::testsupport::text("sid-storage")])
        .await;
    let failed = compact(&fixture, "sid-storage").await;
    assert!(
        matches!(
            failed,
            Err(CompactError::Storage(ContextError::Unsupported))
        ),
        "{failed:?}"
    );
    fixture.close().await;
}
