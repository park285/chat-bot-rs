UPDATE mention_inbox_items
SET state = 'ignored',
    claim_id = NULL,
    resolution_reason = 'permanent_failure',
    consumed_at = ?2,
    updated_at = ?2
WHERE claim_id = ?1
  AND state = 'claimed'
