SELECT
    (SELECT body FROM session_context_parts WHERE session_id = ?1 AND part = 'recent_meta' AND (expires_at IS NULL OR expires_at > ?2)),
    (SELECT body FROM session_context_parts WHERE session_id = ?1 AND part = 'meta' AND (expires_at IS NULL OR expires_at > ?2))
