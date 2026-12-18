UPDATE session_catalog_active SET expires_at = ?4
WHERE room_id = ?1 AND user_id = ?2 AND session_id = ?3 AND (expires_at IS NULL OR expires_at > ?5)
