UPDATE session_context_parts AS p SET expires_at = ?3 + ?2 * 1000
FROM session_metadata AS m WHERE m.session_id = ?1 AND p.session_id = m.session_id
AND NOT (m.pinned AND (m.pin_expires_at IS NULL OR m.pin_expires_at > ?3))
