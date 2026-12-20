SELECT body_hash, expires_at FROM chat_summary_notices
WHERE room_hash = ?1 AND expires_at > ?2
