SELECT EXISTS (
    SELECT 1 FROM session_catalog_index
    WHERE room_id = ?1 AND user_id = ?2 AND session_id = ?3
      AND (expires_at IS NULL OR expires_at > ?4)
    UNION ALL
    SELECT 1 FROM chatbot_pending_answer_sessions
    WHERE room_id = ?1 AND user_id = ?2 AND session_id = ?3
)
