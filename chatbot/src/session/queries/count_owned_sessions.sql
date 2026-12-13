SELECT count(*)
FROM session_catalog_index
WHERE room_id = ?1 AND user_id = ?2 AND (expires_at IS NULL OR expires_at > ?3)
