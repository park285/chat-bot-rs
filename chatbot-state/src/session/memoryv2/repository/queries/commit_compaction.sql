SELECT EXISTS (SELECT 1 FROM session_metadata WHERE session_id = ?1) AND NOT EXISTS (SELECT 1 FROM session_deletion_tombstones WHERE session_id = ?1)
