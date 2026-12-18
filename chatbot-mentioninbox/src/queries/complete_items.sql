UPDATE mention_inbox_items
SET state = 'delivered',
    resolution_reason = 'delivered',
    consumed_at = ?2,
    updated_at = ?2
WHERE claim_id = ?1
  AND state = 'claimed'
