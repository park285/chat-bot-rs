use chatbot_quota::usage;

use chatbot_session::prune_turn_applications_before;
use chatbot_state::storage::statedb::StateDb;
use std::future::Future;
use std::sync::Arc;
use std::time::SystemTime;
use tokio::time::Instant;

use super::prune::{PruneError, Target};

pub fn state_targets(db: &Arc<StateDb>) -> Vec<Target> {
    vec![
        bind(db, "draw_claims", |db, _, limit, deadline| async move {
            chatbot_quota::expire_due_draw_claims(&db, limit, Some(deadline)).await
        }),
        bind(
            db,
            "draw_operations",
            |db, before, limit, deadline| async move {
                chatbot_quota::prune_terminal_draw_operations(&db, before, limit, Some(deadline))
                    .await
            },
        ),
        bind(
            db,
            "question_replies",
            |db, before, limit, deadline| async move {
                usage::prune_replies_before(&db, before, limit, Some(deadline)).await
            },
        ),
        bind(
            db,
            "turn_applications",
            |db, before, limit, deadline| async move {
                prune_turn_applications_before(&db, before, limit, Some(deadline)).await
            },
        ),
        bind(
            db,
            "session_deletions",
            |db, before, limit, deadline| async move {
                usage::prune_session_deletions_before(&db, before, limit, Some(deadline)).await
            },
        ),
        bind(
            db,
            "ai_usage_ledger",
            |db, before, limit, deadline| async move {
                usage::prune_ledger_before(&db, before, limit, Some(deadline)).await
            },
        ),
        bind(
            db,
            "image_usage",
            |db, before, limit, deadline| async move {
                chatbot_quota::prune_usage_before(&db, before, limit, Some(deadline)).await
            },
        ),
    ]
}

fn bind<F, R, E>(db: &Arc<StateDb>, name: &'static str, prune: F) -> Target
where
    F: Fn(Arc<StateDb>, SystemTime, usize, Instant) -> R + Send + Sync + 'static,
    R: Future<Output = Result<usize, E>> + Send + 'static,
    E: std::error::Error + Send + Sync + 'static,
{
    let db = Arc::clone(db);
    Target::new(name, move |before, limit, deadline| {
        let pruned = prune(Arc::clone(&db), before, limit, deadline);
        async move { pruned.await.map_err(PruneError::from) }
    })
}
