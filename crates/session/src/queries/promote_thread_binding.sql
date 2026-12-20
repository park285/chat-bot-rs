UPDATE session_thread_bindings
SET binding_kind = 'explicit_load'
WHERE room_id = ?1 AND user_id = ?2 AND thread_id = ?3 AND session_id = ?4 AND binding_kind <> 'explicit_load'
