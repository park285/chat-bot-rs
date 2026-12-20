use std::collections::HashSet;
use std::time::SystemTime;

use chatbot_platform::digest::sha256;
use chatbot_state::storage::statedb::{duration_ms, unix_ms};
use sqlitedb::rusqlite::{self, Connection, OptionalExtension, params};
use tokio::time::Instant;

use super::{CursorError, SummaryCursors, write_options};
use crate::chatstats::MAX_LOOKBACK_SECONDS;
use crate::chatstats::summary::MAX_JOB_DURATION;

const SAVE: &str = include_str!("../queries/save_notice.sql");
const READ: &str = include_str!("../queries/read_notices.sql");
const LEGACY: &str = include_str!("../queries/legacy_notices.sql");
const PRUNE: &str = include_str!("../queries/prune_notices.sql");
const PRUNE_LEGACY: &str = include_str!("../queries/prune_legacy_rooms.sql");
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
    imported: Option<(i64, NoticeHashes)>,
}

impl PriorNotices {
    pub(in crate::chatstats) fn contains(&self, text: &str, created_at: i64) -> bool {
        let initial = self
            .imported
            .as_ref()
            .filter(|(cutoff, _)| created_at <= *cutoff);
        if initial.is_none() && self.saved.is_empty() {
            return false;
        }
        let hash = sha256(text.trim().as_bytes());
        self.saved.contains(&hash) || initial.is_some_and(|(_, bodies)| bodies.contains(&hash))
    }
}

#[derive(Clone, Copy)]
pub(in crate::chatstats) struct NoticeSet {
    current: NoticeHashes,
    initial: Option<NoticeHashes>,
}

impl NoticeSet {
    pub(in crate::chatstats) fn new(texts: [&str; 3], initial: Option<NoticeHashes>) -> Self {
        let current = texts.map(|text| sha256(text.trim().as_bytes()));
        Self {
            current,
            initial: initial.filter(|prior| prior != &current),
        }
    }

    fn read(
        &self,
        db: &Connection,
        room: Digest,
        legacy_room: Option<&str>,
    ) -> rusqlite::Result<(PriorNotices, bool)> {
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
        let cutoff = if let Some(raw) = legacy_room {
            db.prepare_cached(LEGACY)?
                .query_row(params![raw, now.saturating_sub(LOOKBACK_MS)], |row| {
                    row.get(0)
                })
                .optional()?
        } else {
            None
        };
        let notices = PriorNotices {
            saved: prior,
            imported: cutoff.zip(self.initial),
        };
        Ok((notices, fresh.contains(&false)))
    }
}

impl SummaryCursors {
    pub(in crate::chatstats) async fn notices(
        &self,
        room: &str,
        notices: NoticeSet,
        deadline: Instant,
    ) -> Result<PriorNotices, CursorError> {
        let legacy_room = notices.initial.map(|_| room.trim().to_owned());
        let room = sha256(room.trim().as_bytes());
        let (prior, refresh) = self
            .db
            .read(move |db| {
                notices
                    .read(db, room, legacy_room.as_deref())
                    .map_err(CursorError::Select)
            })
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
                tx.prepare_cached(PRUNE_LEGACY)?
                    .execute([now.saturating_sub(LOOKBACK_MS)])?;
                Ok(prior)
            })
            .await
            .map_err(CursorError::Delivery)
    }
}
