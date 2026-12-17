SELECT
    EXISTS (SELECT 1 FROM session_metadata WHERE room_id = ?1 AND user_id = ?2 AND session_id = ?4)
        AND NOT EXISTS (SELECT 1 FROM session_deletion_tombstones WHERE session_id = ?4),
    (SELECT session_id FROM session_metadata
     WHERE room_id = ?1 AND user_id = ?2 AND thread_id = ?3
     ORDER BY updated_at DESC, seq DESC LIMIT 1),
    (SELECT session_id FROM session_thread_bindings
     WHERE room_id = ?1 AND user_id = ?2 AND thread_id = ?3)
