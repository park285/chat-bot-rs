UPDATE session_context_parts
SET expires_at = iif(?2, NULL, ?4 + ?3 * 1000)
WHERE session_id = ?1 AND (expires_at IS NULL OR expires_at > ?4)
