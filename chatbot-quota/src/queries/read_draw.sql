SELECT room_id, user_id, session_id, thread_id, thread_scope, charged, claim_token, state, remaining
FROM draw_operations WHERE message_id = ?1
