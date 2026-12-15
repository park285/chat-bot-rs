use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::{self, Connection, StatementStatus, params};

use super::super::queries::{CLAIM_CANDIDATES, PARTITION_HEADS};
use super::super::store::{heads, sql_count};
use crate::tests::support::TempState;

const SEED: &str = "
WITH RECURSIVE rows(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM rows WHERE n < ?1)
INSERT INTO iris_webhook_inbox(id,scope,message_id,ordering_key,payload,status,attempts,available_at,created_at,updated_at)
SELECT n,'chatbotrs','m'||n,'p'||(n%?2),'{}','pending',0,100+(n*17)%11,20+(n*7)%5,20 FROM rows";

const REFERENCE: &str = "
SELECT id,available_at FROM iris_webhook_inbox
WHERE id IN (
    SELECT min(id) FROM iris_webhook_inbox
    WHERE scope='chatbotrs' AND status IN ('pending','processing')
    GROUP BY ordering_key
)
AND status='pending' AND available_at<=?1
ORDER BY available_at,created_at,id LIMIT ?2";

fn compare(db: &Connection) -> rusqlite::Result<()> {
    let mut reference = db.prepare(REFERENCE)?;
    for now in [99, 100, 102, 106, 110] {
        for limit in [0, 1, 2, 3, 8, 16, 64, 1024] {
            let expected = reference
                .query_map(params![now, sql_count(limit)], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .collect::<Result<Vec<(i64, i64)>, _>>()?;
            assert_eq!(heads(db, now, limit)?, expected, "now={now} limit={limit}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn two_index_selection_matches_the_oldest_live_id_for_every_partition() {
    let state = TempState::open().await;
    state.db.write(WriteOptions::default(), |tx| {
        for keys in [1,2,3,11,23,128,257] {
            tx.execute("DELETE FROM iris_webhook_inbox",[])?;
            tx.execute(SEED,[257,keys])?;
            compare(tx)?;
            tx.execute("UPDATE iris_webhook_inbox SET status='processing',claim_token='held',lease_until=150 WHERE id%7=1",[])?;
            tx.execute("UPDATE iris_webhook_inbox SET status='completed',terminal_at=150 WHERE id%7=2",[])?;
            tx.execute("UPDATE iris_webhook_inbox SET status='manual_review',terminal_at=150,terminal_reason='outcome_unknown' WHERE id%7=3",[])?;
            compare(tx)?;
        }
        Ok::<_,rusqlite::Error>(())
    }).await.expect("compare");
    state.close().await;
}

fn steps(db: &Connection) -> rusqlite::Result<i32> {
    let mut count = 0;
    for query in [CLAIM_CANDIDATES, PARTITION_HEADS] {
        count += db
            .prepare_cached(query)?
            .reset_status(StatementStatus::VmStep);
    }
    Ok(count)
}

#[tokio::test]
async fn neither_a_long_blocked_prefix_nor_a_single_large_partition_forces_a_full_walk() {
    let state = TempState::open().await;
    state.db.write(WriteOptions::default(), |tx| {
        tx.execute(SEED,[8192,8192])?;
        tx.execute("UPDATE iris_webhook_inbox SET available_at=90 WHERE id<=128",[])?;
        tx.execute("UPDATE iris_webhook_inbox SET ordering_key='busy' WHERE id<=128",[])?;
        tx.execute("UPDATE iris_webhook_inbox SET status='processing',claim_token='held',lease_until=150 WHERE id=1",[])?;
        steps(tx)?;
        assert_eq!(heads(tx,110,16)?.len(),16);
        let mixed=steps(tx)?;
        assert!((1..30000).contains(&mixed),"mixed={mixed}");
        tx.execute("UPDATE iris_webhook_inbox SET ordering_key='busy'",[])?;
        assert_eq!(heads(tx,110,16)?.len(),0);
        let one=steps(tx)?;
        assert!((1..1000).contains(&one),"one={one}");
        Ok::<_,rusqlite::Error>(())
    }).await.expect("bounded scans");
    state.close().await;
}
