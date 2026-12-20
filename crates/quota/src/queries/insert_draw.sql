INSERT INTO draw_operations (
    message_id, room_id, user_id, session_id, thread_id, thread_scope, quota_date, charged, remaining, state,
    claim_token, claim_expires_at, created_at, updated_at
)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, -1, 'reserved', ?9, ?10, ?11, ?11)
ON CONFLICT (message_id) DO NOTHING
