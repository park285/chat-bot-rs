UPDATE mention_inbox_items
SET state = 'claimed',
    claim_id = ?1,
    updated_at = ?3
WHERE id IN (SELECT ids.value FROM json_each(?2) AS ids)
  AND state = 'pending'
