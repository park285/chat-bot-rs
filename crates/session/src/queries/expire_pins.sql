UPDATE session_metadata SET pinned = 0, pin_expires_at = NULL
WHERE session_id IN (
    SELECT session_id FROM session_metadata WHERE pin_expires_at <= ?2 ORDER BY pin_expires_at LIMIT ?1
)
