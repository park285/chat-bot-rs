INSERT INTO chat_summary_notices (room_hash, body_hash, expires_at)
VALUES (?1, ?2, ?3)
ON CONFLICT (room_hash, body_hash) DO UPDATE SET expires_at = excluded.expires_at
WHERE chat_summary_notices.expires_at <= ?4
