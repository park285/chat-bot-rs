SELECT NOT EXISTS (SELECT 1 FROM session_deletion_tombstones WHERE session_id = ?1)
   AND coalesce((
       SELECT room_id = ?2 AND user_id = ?3
       FROM session_metadata WHERE session_id = ?1
   ), NOT ?4)
