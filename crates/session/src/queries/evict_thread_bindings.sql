DELETE FROM session_thread_bindings
WHERE room_id = ?1 AND user_id = ?2 AND thread_id IN (
    SELECT thread_id FROM session_thread_bindings
    WHERE room_id = ?1 AND user_id = ?2
    ORDER BY created_at DESC, thread_id DESC
    LIMIT -1 OFFSET ?3
)
