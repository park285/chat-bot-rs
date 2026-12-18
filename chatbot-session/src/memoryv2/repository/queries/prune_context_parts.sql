DELETE FROM session_context_parts WHERE rowid IN (
SELECT rowid FROM session_context_parts WHERE expires_at <= ?2
ORDER BY expires_at, session_id, part LIMIT ?1)
