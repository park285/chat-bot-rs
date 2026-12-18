INSERT INTO user_preferences (user_id, thread_replies_enabled, created_at, updated_at)
VALUES (?1, ?2, ?3, ?3)
ON CONFLICT (user_id) DO UPDATE
SET thread_replies_enabled = excluded.thread_replies_enabled,
    updated_at = excluded.updated_at
