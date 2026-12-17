SELECT body FROM session_context_parts WHERE session_id = ?1 AND part = ?2 AND (?3 OR expires_at IS NULL OR expires_at > ?4)
