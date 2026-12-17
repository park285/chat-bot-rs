use std::path::Path;

use chatbot_state::storage::statedb::{self, StateDb, migrations, options};
use sqlitedb::{Db, DbPath, WriteOptions};

use crate::quota::expire_due_draw_claims;

const LEGACY: &str = r#"
INSERT INTO iris_webhook_inbox
    (id, scope, message_id, ordering_key, payload, status, attempts, available_at, created_at, updated_at)
VALUES
    (1,'chatbotrs','new','room','{"k":1}','pending',0,10,10,10),
    (2,'chatbotrs','staged','room','{"k":2}','pending',1,10,10,10),
    (3,'chatbotrs','paid','room','{"k":3}','pending',2,10,10,10),
    (4,'chatbotrs','delivered','room','{"k":4}','pending',1,10,10,10),
    (5,'chatbotrs','draw','room','{"k":5}','pending',1,10,10,10),
    (6,'chatbotrs','emoticon','room','{"k":6}','pending',1,10,10,10),
    (8,'chatbotrs','message:8','room','{"k":8}','pending',1,10,10,10),
    (9,'chatbotrs','message:긴글','room','{"k":9}','pending',1,10,10,10),
    (10,'chatbotrs','message:10','room','{"k":10}','pending',1,10,10,10),
    (11,'chatbotrs','draw:released','room','{"k":11}','pending',1,10,10,10),
    (13,'chatbotrs','rejected:question','room','{"k":13}','pending',1,10,10,10),
    (14,'chatbotrs','rejected:draw','room','{"k":14}','pending',1,10,10,10),
    (15,'chatbotrs','rejected:second','room','{"k":15}','pending',2,10,10,10),
    (16,'chatbotrs','rejected:later-deferral','room','{"k":16}','pending',1,10,10,10);
INSERT INTO iris_webhook_inbox
    (id,scope,message_id,ordering_key,payload,status,attempts,available_at,claim_token,lease_until,created_at,updated_at)
VALUES (7,'chatbotrs','processing','room','{"k":7}','processing',1,10,'original',99,10,10),
       (12,'chatbotrs','draw:reserved','room','{"k":12}','processing',1,10,'reserved',99,10,10);
INSERT INTO chatbot_webhook_inbox_metadata(inbox_id,retry_scheduled)
SELECT id, attempts > 0 FROM iris_webhook_inbox;
UPDATE chatbot_webhook_inbox_metadata SET last_error='rejected' WHERE inbox_id IN (2,7,13,14,15,16);
UPDATE chatbot_webhook_inbox_metadata SET retry_scheduled=0 WHERE inbox_id=16;
INSERT INTO question_reply_outbox
    (canonical_message_id,user_id,room_id,thread_id,thread_scope,client_request_id,reply_text,storage_text,
     input_tokens,output_tokens,total_tokens,cached_input_tokens,reasoning_output_tokens,model,reply_kind,state,created_at,delivered_at)
VALUES
    ('staged','u','r','',0,'answer','reply','text',1,2,3,0,0,'m','answer','staged',10,NULL),
    ('delivered','u','r','',0,'notice','notice','',0,0,0,0,0,'','notice','delivered',10,11);
INSERT INTO question_reply_outbox
    (canonical_message_id,user_id,room_id,thread_id,thread_scope,client_request_id,reply_text,storage_text,
     input_tokens,output_tokens,total_tokens,cached_input_tokens,reasoning_output_tokens,model,reply_kind,state,created_at,delivered_at,terminal_at)
VALUES
    ('message:8','u','r','',0,'chatbotrs:v1:message:8:long-text-error:0','notice','',0,0,0,0,0,'','notice','delivered',10,11,NULL),
    ('message:긴글','u','r','',0,'df1b7fc0e0fd99b27b441a69b7b4e0671908b652020c152e5c3788735cebe8c4','notice','',0,0,0,0,0,'','notice','finalized',10,11,12),
    ('message:10','u','r','',0,'chatbotrs:v1:message:8:long-text-error:0','notice','',0,0,0,0,0,'','notice','finalized',10,11,12);
INSERT INTO draw_operations
    (message_id,room_id,user_id,session_id,thread_id,thread_scope,quota_date,charged,remaining,state,claim_token,claim_expires_at,created_at,updated_at,terminal_at)
VALUES ('draw','r','u','s','',0,'2026-07-01',1,1,'handoff_completed','draw',9,9,9,9),
       ('draw:released','r','u','s','',0,'2026-07-01',1,1,'released','r1',9,9,9,9),
       ('draw:reserved','r','u','s','',0,'2026-07-01',1,0,'reserved','r2',9,9,9,NULL),
       ('rejected:draw','r','u','s','',0,'2026-07-01',1,1,'released','r3',9,9,9,9);
INSERT INTO image_quota_usage(user_id,used_date,usage_count) VALUES ('u','2026-07-01',2);
INSERT INTO session_metadata(session_id,room_id,user_id,thread_id,seq,pinned,created_at,updated_at)
VALUES ('s','r','u','thread',1,1,1,1),('other','r','u','thread-2',2,1,1,1);
INSERT INTO session_context_parts(session_id,part)
VALUES ('s','applied_exchanges'),('other','applied_exchanges');
INSERT INTO session_context_items(session_id,part,item_key)
VALUES ('s','applied_exchanges','draw'),('s','applied_exchanges','old'),('s','applied_exchanges','unproven'),('other','applied_exchanges','retired');
INSERT INTO draw_operations
    (message_id,room_id,user_id,session_id,thread_id,thread_scope,quota_date,charged,remaining,state,claim_token,claim_expires_at,created_at,updated_at,terminal_at)
VALUES ('old','r','u','s','',0,'2026-07-01',1,1,'handoff_completed','t1',9,9,9,9),
       ('retired','r','u','other','',0,'2026-07-01',1,1,'handoff_completed','t2',9,9,9,9);
INSERT INTO emoticon_command_replies
    (canonical_message_id,room_id,user_id,pack_name,pack_revision,item_key,content_sha256,client_request_id,content_type,data,state,created_at)
VALUES ('emoticon','r','u','p',1,'k',zeroblob(32),'req','image/png',x'','handoff_completed',10);
"#;

async fn seed(path: &Path) {
    let db = Db::open(DbPath::try_from(path).expect("path"), options())
        .await
        .expect("old database");
    let legacy = migrations().into_iter().take(7).collect::<Vec<_>>();
    db.migrate(&legacy).await.expect("0007");
    db.write(WriteOptions::default(), |tx| tx.execute_batch(LEGACY))
        .await
        .expect("legacy work");
    db.close().await.expect("close before upgrading");
}

async fn assert_preserved(db: &StateDb) {
    let queries = [
        (
            "SELECT count(*) FROM iris_webhook_inbox WHERE id IN (1,4,5,6,13,14,16) AND status='pending' AND json_extract(payload,'$.k')=id",
            7,
        ),
        (
            "SELECT count(*) FROM iris_webhook_inbox AS i JOIN chatbot_webhook_inbox_metadata AS m ON i.id=m.inbox_id WHERE i.id IN (2,3,7,11,12,15) AND m.command_effect='legacy' AND m.retry_scheduled=0 AND i.status='manual_review' AND i.terminal_reason='outcome_unknown' AND i.payload='{}' AND i.claim_token IS NULL AND i.lease_until IS NULL",
            6,
        ),
        (
            "SELECT count(*) FROM question_reply_outbox WHERE canonical_message_id='staged' AND reply_text='reply' AND state='staged'",
            1,
        ),
        (
            "SELECT count(*) FROM chatbot_inbox_command_state WHERE message_id='delivered' AND decision='finalize'",
            1,
        ),
        (
            "SELECT count(*) FROM chatbot_inbox_command_state WHERE command_effect='long_text' AND ((id=8 AND decision='finalize_permanent') OR (id=9 AND decision='permanent'))",
            2,
        ),
        (
            "SELECT count(*) FROM chatbot_inbox_command_state WHERE id=10 AND command_effect IS NULL AND decision='finished'",
            1,
        ),
        (
            "SELECT count(*) FROM session_context_items WHERE part='applied_exchanges' AND item_key IN ('old','retired')",
            0,
        ),
        (
            "SELECT count(*) FROM session_context_items WHERE part='applied_exchanges' AND item_key IN ('draw','unproven')",
            2,
        ),
        (
            "SELECT count(*) FROM session_context_parts WHERE part='applied_exchanges' AND session_id='other'",
            0,
        ),
        ("SELECT count(*) FROM pragma_foreign_key_check", 0),
    ];
    for (sql, expected) in queries {
        let actual = db
            .read(move |conn| {
                Ok::<_, sqlitedb::Error>(conn.query_row(sql, [], |row| row.get::<_, i64>(0))?)
            })
            .await
            .expect("check upgrade");
        assert_eq!(actual, expected, "{sql}");
    }
}

async fn assert_released_once(db: &StateDb, expected: usize) {
    let expired = expire_due_draw_claims(db, 8, None)
        .await
        .expect("release unattempted image charge");
    assert_eq!(expired, expected);
    let counts = db.read(|conn| {
        let released = conn.query_row(
            "SELECT count(*) FROM draw_operations WHERE message_id IN ('draw:reserved','draw:released') AND state='released'",
            [],
            |row| row.get::<_, i64>(0),
        )?;
        let usage = conn.query_row(
            "SELECT usage_count FROM image_quota_usage WHERE user_id='u' AND used_date='2026-07-01'",
            [],
            |row| row.get::<_, i64>(0),
        )?;
        Ok::<_, sqlitedb::Error>((released,usage))
    }).await.expect("refund");
    assert_eq!(counts, (2, 1));
}

#[tokio::test]
async fn upgrading_from_0007_stops_unproven_attempts_and_keeps_receipts_and_untouched_work() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("state").join("chatbotrs-state.db");
    seed(&path).await;
    for expected in [1, 0] {
        let db = statedb::open(path.clone()).await.expect("upgrade");
        assert_released_once(&db, expected).await;
        assert_preserved(&db).await;
        db.close().await.expect("close");
    }
}
