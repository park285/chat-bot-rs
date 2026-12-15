SELECT EXISTS (
    SELECT 1 FROM draw_operations
    WHERE message_id = ?1 AND claim_token = ?2 AND state = ?4 AND claim_expires_at > ?3
      AND NOT EXISTS (SELECT 1 FROM session_deletion_tombstones WHERE session_id = draw_operations.session_id)
)
