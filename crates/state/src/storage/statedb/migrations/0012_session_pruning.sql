CREATE INDEX session_metadata_age ON session_metadata (updated_at);

CREATE INDEX draw_operations_active_session ON draw_operations (session_id)
    WHERE session_id <> '' AND state IN ('reserved', 'provider_started');

CREATE INDEX pending_answer_owner ON question_reply_outbox (room_id, user_id, active_session_id)
    WHERE state IN ('staged', 'delivered') AND active_session_id <> '';

CREATE VIEW chatbot_pending_answer_sessions AS
SELECT q.room_id, q.user_id, q.active_session_id AS session_id
FROM question_reply_outbox AS q
WHERE q.state IN ('staged', 'delivered')
  AND q.active_session_id <> ''
  AND EXISTS (
      SELECT 1 FROM session_metadata AS m
      WHERE m.session_id = q.active_session_id
        AND m.room_id = q.room_id AND m.user_id = q.user_id
  )
  AND NOT EXISTS (
      SELECT 1 FROM session_deletion_tombstones AS t
      WHERE t.session_id = q.active_session_id
  );
