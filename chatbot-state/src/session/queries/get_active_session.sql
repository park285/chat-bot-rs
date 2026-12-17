SELECT session_id, activation_id FROM session_catalog_active WHERE room_id = ?1 AND user_id = ?2
AND (expires_at IS NULL OR expires_at > ?3)
