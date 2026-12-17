SELECT session_id, score FROM session_catalog_index
WHERE room_id = ?1 AND user_id = ?2 AND (expires_at IS NULL OR expires_at > ?4)
ORDER BY score DESC, session_id DESC LIMIT ?3
