SELECT id
FROM mention_inbox_items
WHERE room_id = ?1
  AND target_user_id = ?2
  AND state = 'pending'
  AND mentioned_at <= ?3
ORDER BY mentioned_at, id
LIMIT ?4
