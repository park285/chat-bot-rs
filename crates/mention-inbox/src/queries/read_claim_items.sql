SELECT id, state
FROM mention_inbox_items
WHERE claim_id = ?1
ORDER BY id
