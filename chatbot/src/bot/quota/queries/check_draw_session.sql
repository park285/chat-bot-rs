SELECT EXISTS (
    SELECT 1 FROM draw_operations
    WHERE message_id = ?1 AND claim_token = ?2 AND state = 'provider_started' AND claim_expires_at > ?3
      AND room_id = ?4 AND user_id = ?5 AND session_id = ?6
      AND NOT EXISTS (SELECT 1 FROM session_deletion_tombstones WHERE session_id = ?6)
)
