UPDATE mention_inbox_items
SET state = 'ignored',
    resolution_reason = 'expired',
    consumed_at = ?4,
    updated_at = ?4
WHERE room_id = ?1
  AND target_user_id = ?2
  AND state = 'pending'
  AND mentioned_at < ?3
