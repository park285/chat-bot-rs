SELECT session_id, room_id, user_id, thread_id, seq, coalesce(preview, ''),
       turn_count, pinned AND (pin_expires_at IS NULL OR pin_expires_at > ?4), created_at, updated_at
FROM session_metadata
WHERE room_id = ?1 AND user_id = ?2 AND seq = ?3
