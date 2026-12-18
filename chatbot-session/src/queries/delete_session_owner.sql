SELECT EXISTS (
    SELECT 1 FROM session_metadata
    WHERE room_id = ?1 AND user_id = ?2 AND session_id = ?3
      AND EXISTS (SELECT 1 FROM session_deletion_tombstones WHERE session_id = ?3)
)
