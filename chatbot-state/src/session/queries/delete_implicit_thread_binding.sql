DELETE FROM session_thread_bindings
WHERE room_id = ?1 AND user_id = ?2 AND thread_id = ?3 AND binding_kind = 'implicit_reply'
