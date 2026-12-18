UPDATE session_metadata SET pinned = ?2, pin_expires_at = NULL, updated_at = ?3
WHERE session_id = ?1 AND NOT EXISTS (SELECT 1 FROM session_deletion_tombstones WHERE session_id = ?1)
