SELECT count(session_id)
FROM session_metadata
WHERE room_id = ?1 AND user_id = ?2 AND pinned
AND (pin_expires_at IS NULL OR pin_expires_at > ?3)
