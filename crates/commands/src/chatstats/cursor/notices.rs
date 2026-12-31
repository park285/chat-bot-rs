use std::collections::HashSet;
use std::time::SystemTime;

use chatbot_platform::digest::sha256;
use chatbot_state::storage::statedb::{duration_ms, unix_ms};
use sqlitedb::rusqlite::{self, Connection, params};
use tokio::time::Instant;

use super::{CursorError, SummaryCursors, write_options};
use crate::chatstats::MAX_LOOKBACK_SECONDS;
use crate::chatstats::summary::MAX_JOB_DURATION;

const SAVE: &str = include_str!("../queries/save_notice.sql");
const READ: &str = include_str!("../queries/read_notices.sql");
const PRUNE: &str = include_str!("../queries/prune_notices.sql");
const LOOKBACK_MS: i64 = MAX_LOOKBACK_SECONDS * 1000 + 1000;
const REFRESH_MS: i64 = 24 * 60 * 60 * 1000;

type Digest = [u8; 32];
type NoticeHashes = [Digest; 3];

fn minimum_expiry(now: i64) -> i64 {
    now.saturating_add(LOOKBACK_MS)
        .saturating_add(duration_ms(MAX_JOB_DURATION))
}

pub(in crate::chatstats) struct PriorNotices {
    saved: HashSet<Digest>,
}

impl PriorNotices {
    pub(in crate::chatstats) fn contains(&self, text: &str) -> bool {
        if self.saved.is_empty() {
            return false;
        }
        let hash = sha256(text.trim().as_bytes());
        self.saved.contains(&hash)
    }
}

#[derive(Clone, Copy)]
pub(in crate::chatstats) struct NoticeSet {
    current: NoticeHashes,
}

impl NoticeSet {
    pub(in crate::chatstats) fn new(texts: [&str; 3]) -> Self {
        let current = texts.map(|text| sha256(text.trim().as_bytes()));
        Self { current }
    }

    fn read(&self, db: &Connection, room: Digest) -> rusqlite::Result<(PriorNotices, bool)> {
        let now = unix_ms(SystemTime::now());
        let refresh = minimum_expiry(now);
        let mut prior = HashSet::new();
        let mut fresh = [false; 3];
        let mut statement = db.prepare_cached(READ)?;
        let mut rows = statement.query(params![room, now])?;
        while let Some(row) = rows.next()? {
            let body: Digest = row.get(0)?;
            if !self.current.contains(&body) {
                prior.insert(body);
                continue;
            }
            if row.get::<_, i64>(1)? <= refresh {
                continue;
            }
            for (index, hash) in self.current.iter().enumerate() {
                fresh[index] |= body == *hash;
            }
        }
        Ok((PriorNotices { saved: prior }, fresh.contains(&false)))
    }
}

impl SummaryCursors {
    pub(in crate::chatstats) async fn notices(
        &self,
        room: &str,
        notices: NoticeSet,
        deadline: Instant,
    ) -> Result<PriorNotices, CursorError> {
        let room = sha256(room.trim().as_bytes());
        let (prior, refresh) = self
            .db
            .read(move |db| notices.read(db, room).map_err(CursorError::Select))
            .await?;
        if !refresh {
            return Ok(prior);
        }
        self.db
            .write(write_options(deadline), move |tx| {
                let now = tx.now_ms();
                let refresh = minimum_expiry(now);
                let expires = refresh.saturating_add(REFRESH_MS);
                let mut save = tx.prepare_cached(SAVE)?;
                for body in notices.current {
                    save.execute(params![room, body, expires, refresh])?;
                }
                tx.prepare_cached(PRUNE)?.execute([now])?;
                Ok(prior)
            })
            .await
            .map_err(CursorError::Delivery)
    }
}
