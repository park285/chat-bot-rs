UPDATE session_metadata
SET turn_count = 0,
    updated_at = ?2
WHERE session_id = ?1
