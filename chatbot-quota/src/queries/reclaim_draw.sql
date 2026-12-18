UPDATE draw_operations SET state = 'reserved', claim_token = ?2, quota_date = ?3, remaining = -1,
    claim_expires_at = ?5 + ?4, terminal_at = NULL, terminal_reason = '', updated_at = ?5
WHERE message_id = ?1 AND state = 'released'
