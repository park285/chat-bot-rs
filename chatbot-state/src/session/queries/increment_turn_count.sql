UPDATE session_metadata
SET turn_count = turn_count + 1,
    preview = coalesce(nullif(?2, ''), preview),
    updated_at = ?3
WHERE session_id = ?1
