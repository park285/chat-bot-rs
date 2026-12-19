UPDATE mention_inbox_items
SET state = 'ignored',
    resolution_reason = 'expired',
    consumed_at = ?3,
    updated_at = ?3
WHERE id IN (
    SELECT id
    FROM mention_inbox_items
    WHERE state = 'pending'
      AND mentioned_at < ?1
    ORDER BY mentioned_at, id
    LIMIT ?2
)
