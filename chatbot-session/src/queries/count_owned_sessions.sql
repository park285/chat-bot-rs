SELECT (
    SELECT count(*) FROM session_catalog_index
    WHERE room_id = ?1 AND user_id = ?2
      AND (expires_at IS NULL OR expires_at > ?3)
) + (
    SELECT count(DISTINCT p.session_id)
    FROM chatbot_pending_answer_sessions AS p
    WHERE p.room_id = ?1 AND p.user_id = ?2
      AND NOT EXISTS (
          SELECT 1 FROM session_catalog_index AS i
          WHERE i.room_id = ?1 AND i.user_id = ?2 AND i.session_id = p.session_id
            AND (i.expires_at IS NULL OR i.expires_at > ?3)
      )
)
