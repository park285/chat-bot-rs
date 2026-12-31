use std::assert_matches;
use std::collections::HashMap;

use proptest::prelude::*;

use super::{Fixture, LEASE, request, text};
use crate::{DrawOperation, DrawOutcome, DrawState, Error, expire_due_draw_claims};

#[derive(Clone, Copy, Debug)]
enum Step {
    Reserve(u8),
    Start(u8),
    StartStale(u8),
    Finish(u8, u8),
    FinishStale(u8, u8),
    Check(u8),
    Expire(u8),
    Sweep,
}

#[derive(Clone, Debug)]
struct RefRow {
    state: DrawState,
    charged: bool,
    live: bool,
    op: Option<DrawOperation>,
    stale_op: Option<DrawOperation>,
}

#[derive(Clone, Default)]
struct Reference {
    rows: HashMap<String, RefRow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReserveExpectation {
    Fresh,
    Existing(DrawState),
    Exceeded(i64),
}

impl Reference {
    fn counted(&self) -> i64 {
        let count = self
            .rows
            .values()
            .filter(|row| {
                row.charged
                    && matches!(
                        row.state,
                        DrawState::Reserved
                            | DrawState::ProviderStarted
                            | DrawState::HandoffCompleted
                            | DrawState::Failed
                            | DrawState::Unknown
                    )
            })
            .count();
        i64::try_from(count).expect("counted rows fit i64")
    }

    fn plan_reserve(&self, id: &str, limit: i64) -> ReserveExpectation {
        let mut simulated = self.clone();
        simulated.apply_sweep_id(id);
        match simulated.rows.get(id) {
            Some(row) if row.state != DrawState::Released => {
                ReserveExpectation::Existing(row.state)
            }
            _ if simulated.counted() < limit => ReserveExpectation::Fresh,
            _ => ReserveExpectation::Exceeded(limit),
        }
    }

    fn apply_reserve(&mut self, id: &str, op: DrawOperation) {
        self.apply_sweep_id(id);
        let entry = self.rows.entry(id.to_owned()).or_insert_with(|| RefRow {
            state: DrawState::Released,
            charged: false,
            live: true,
            op: None,
            stale_op: None,
        });
        entry.stale_op = entry.op.take();
        entry.state = DrawState::Reserved;
        entry.charged = true;
        entry.live = true;
        entry.op = Some(op);
    }

    fn can_start(&self, id: &str) -> bool {
        self.rows
            .get(id)
            .is_some_and(|row| row.state == DrawState::Reserved && row.live)
    }

    fn apply_start(&mut self, id: &str) {
        if let Some(row) = self.rows.get_mut(id) {
            row.state = DrawState::ProviderStarted;
        }
    }

    fn can_finish(&self, id: &str, outcome: DrawOutcome) -> bool {
        let Some(row) = self.rows.get(id) else {
            return false;
        };
        match (row.state, outcome) {
            (DrawState::Reserved, DrawOutcome::Released | DrawOutcome::Unknown)
            | (DrawState::ProviderStarted, DrawOutcome::Unknown) => true,
            (
                DrawState::ProviderStarted,
                DrawOutcome::HandoffCompleted | DrawOutcome::Failed | DrawOutcome::Released,
            ) => row.live,
            _ => false,
        }
    }

    fn apply_finish(&mut self, id: &str, outcome: DrawOutcome) {
        if let Some(row) = self.rows.get_mut(id) {
            row.state = outcome.state();
            if outcome == DrawOutcome::Released {
                row.charged = false;
            }
        }
    }

    fn can_check(&self, id: &str) -> bool {
        self.rows
            .get(id)
            .is_some_and(|row| row.state == DrawState::ProviderStarted && row.live)
    }

    fn apply_expire(&mut self, id: &str) {
        let Some(row) = self.rows.get_mut(id) else {
            return;
        };
        if matches!(row.state, DrawState::Reserved | DrawState::ProviderStarted) {
            row.live = false;
        }
    }

    fn apply_sweep_id(&mut self, id: &str) {
        let Some(row) = self.rows.get_mut(id) else {
            return;
        };
        if row.live {
            return;
        }
        match row.state {
            DrawState::Reserved => {
                row.state = DrawState::Released;
                row.charged = false;
            }
            DrawState::ProviderStarted => {
                row.state = DrawState::Unknown;
            }
            DrawState::HandoffCompleted
            | DrawState::Failed
            | DrawState::Unknown
            | DrawState::Released => {}
        }
    }

    fn apply_sweep(&mut self) {
        let ids: Vec<String> = self.rows.keys().cloned().collect();
        for id in ids {
            self.apply_sweep_id(&id);
        }
    }
}

const fn step_outcome(tag: u8) -> DrawOutcome {
    match tag % 4 {
        0 => DrawOutcome::Released,
        1 => DrawOutcome::HandoffCompleted,
        2 => DrawOutcome::Failed,
        _ => DrawOutcome::Unknown,
    }
}

fn step_strategy() -> impl Strategy<Value = Vec<Step>> {
    let step = prop_oneof![
        3 => (0u8..3).prop_map(Step::Reserve),
        2 => (0u8..3).prop_map(Step::Start),
        1 => (0u8..3).prop_map(Step::StartStale),
        2 => ((0u8..3), (0u8..4)).prop_map(|(id, tag)| Step::Finish(id, tag)),
        1 => ((0u8..3), (0u8..4)).prop_map(|(id, tag)| Step::FinishStale(id, tag)),
        1 => (0u8..3).prop_map(Step::Check),
        2 => (0u8..3).prop_map(Step::Expire),
        1 => Just(Step::Sweep),
    ];
    prop::collection::vec(step, 1..28)
}

async fn apply_step(fixture: &Fixture, model: &mut Reference, limit: i64, step: Step) {
    match step {
        Step::Reserve(idx) => apply_reserve_step(fixture, model, limit, idx).await,
        Step::Expire(idx) => apply_expire_step(fixture, model, idx).await,
        Step::Sweep => apply_sweep_step(fixture, model).await,
        other => apply_token_step(fixture, model, other).await,
    }
}

async fn apply_token_step(fixture: &Fixture, model: &mut Reference, step: Step) {
    match step {
        Step::Start(idx) => apply_start_step(fixture, model, idx).await,
        Step::StartStale(idx) => apply_start_stale_step(fixture, model, idx).await,
        Step::Finish(idx, tag) => apply_finish_step(fixture, model, idx, step_outcome(tag)).await,
        Step::FinishStale(idx, tag) => {
            apply_finish_stale_step(fixture, model, idx, step_outcome(tag)).await;
        }
        Step::Check(idx) => apply_check_step(fixture, model, idx).await,
        Step::Reserve(_) | Step::Expire(_) | Step::Sweep => {}
    }
}

fn verify_existing_reserve(
    model: &mut Reference,
    id: &str,
    expected_state: DrawState,
    op: &DrawOperation,
) {
    assert!(!op.new, "expected existing reservation for {id}");
    assert_eq!(op.state, expected_state);
    model.apply_sweep_id(id);
    let token = model
        .rows
        .get(id)
        .and_then(|row| row.op.as_ref())
        .map(|row_op| row_op.claim_token.as_str());
    assert_eq!(Some(op.claim_token.as_str()), token);
}

fn verify_reserve_outcome(
    model: &mut Reference,
    id: &str,
    expectation: ReserveExpectation,
    result: Result<DrawOperation, Error>,
) {
    match (expectation, result) {
        (ReserveExpectation::Fresh, Ok(op)) => {
            assert!(op.new, "expected fresh reservation for {id}");
            assert_eq!(op.state, DrawState::Reserved);
            model.apply_reserve(id, op);
        }
        (ReserveExpectation::Existing(state), Ok(op)) => {
            verify_existing_reserve(model, id, state, &op);
        }
        (ReserveExpectation::Exceeded(limit), Err(Error::Exceeded { used, limit: seen })) => {
            assert_eq!(used, limit);
            assert_eq!(seen, limit);
        }
        (expected, actual) => {
            panic!("reserve mismatch for {id}: expected {expected:?}, got {actual:?}");
        }
    }
}

async fn apply_reserve_step(fixture: &Fixture, model: &mut Reference, limit: i64, idx: u8) {
    let id = format!("prop-draw-{idx}");
    let mut req = request(&id);
    req.lease = LEASE;
    let expectation = model.plan_reserve(&id, limit);
    let result = fixture.reserve(req).await;
    verify_reserve_outcome(model, &id, expectation, result);
}

async fn apply_start_step(fixture: &Fixture, model: &mut Reference, idx: u8) {
    let id = format!("prop-draw-{idx}");
    let Some(op) = model.rows.get(&id).and_then(|row| row.op.clone()) else {
        return;
    };
    let expected = model.can_start(&id);
    let actual = fixture.enforcer.start_draw(&op, None).await;
    if expected {
        actual.expect("start_draw should succeed");
        model.apply_start(&id);
    } else {
        assert_matches!(actual, Err(Error::ClaimLost), "{actual:?}");
    }
}

async fn apply_start_stale_step(fixture: &Fixture, model: &Reference, idx: u8) {
    let id = format!("prop-draw-{idx}");
    let Some(stale) = model.rows.get(&id).and_then(|row| row.stale_op.clone()) else {
        return;
    };
    let actual = fixture.enforcer.start_draw(&stale, None).await;
    assert_matches!(actual, Err(Error::ClaimLost), "{actual:?}");
}

async fn apply_finish_step(
    fixture: &Fixture,
    model: &mut Reference,
    idx: u8,
    outcome: DrawOutcome,
) {
    let id = format!("prop-draw-{idx}");
    let Some(op) = model.rows.get(&id).and_then(|row| row.op.clone()) else {
        return;
    };
    let expected = model.can_finish(&id, outcome);
    let actual = fixture.enforcer.finish_draw(&op, outcome, None).await;
    if expected {
        actual.expect("finish_draw should succeed");
        model.apply_finish(&id, outcome);
    } else {
        assert_matches!(actual, Err(Error::ClaimLost), "{actual:?}");
    }
}

async fn apply_finish_stale_step(
    fixture: &Fixture,
    model: &Reference,
    idx: u8,
    outcome: DrawOutcome,
) {
    let id = format!("prop-draw-{idx}");
    let Some(stale) = model.rows.get(&id).and_then(|row| row.stale_op.clone()) else {
        return;
    };
    let actual = fixture.enforcer.finish_draw(&stale, outcome, None).await;
    assert_matches!(actual, Err(Error::ClaimLost), "{actual:?}");
}

async fn apply_check_step(fixture: &Fixture, model: &Reference, idx: u8) {
    let id = format!("prop-draw-{idx}");
    let Some(op) = model.rows.get(&id).and_then(|row| row.op.clone()) else {
        return;
    };
    let expected = model.can_check(&id);
    let actual = fixture.enforcer.check_draw(&op).await;
    if expected {
        actual.expect("check_draw should succeed");
    } else {
        assert_matches!(actual, Err(Error::ClaimLost), "{actual:?}");
    }
}

async fn apply_expire_step(fixture: &Fixture, model: &mut Reference, idx: u8) {
    let id = format!("prop-draw-{idx}");
    let _ = fixture
        .exec(
            "UPDATE draw_operations SET claim_expires_at = 0 WHERE message_id = ?1",
            vec![text(&id)],
        )
        .await;
    model.apply_expire(&id);
}

async fn apply_sweep_step(fixture: &Fixture, model: &mut Reference) {
    expire_due_draw_claims(&fixture.state.db, 16, None)
        .await
        .expect("sweep expired draws");
    model.apply_sweep();
}

async fn assert_matches_db(fixture: &Fixture, model: &Reference, limit: i64, step: Step) {
    let actual_usage = fixture.usage().await;
    assert_eq!(actual_usage, model.counted(), "usage drift at {step:?}");
    assert!(actual_usage <= limit);
    let actual_rows = fixture.all_draw_states().await;
    let expected_rows: HashMap<String, String> = model
        .rows
        .iter()
        .map(|(id, row)| (id.clone(), row.state.as_str().to_owned()))
        .collect();
    assert_eq!(actual_rows, expected_rows, "draw row drift at {step:?}");
}

async fn run_trace(limit: i64, steps: Vec<Step>) {
    let fixture = Fixture::open(limit).await;
    let mut model = Reference::default();
    for step in steps {
        apply_step(&fixture, &mut model, limit, step).await;
        assert_matches_db(&fixture, &model, limit, step).await;
    }
    fixture.close().await;
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]
    #[test]
    fn draw_quota_sqlite_state_machine_matches_reference(
        limit in 1i64..=4,
        steps in step_strategy(),
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");
        runtime.block_on(run_trace(limit, steps));
    }
}
