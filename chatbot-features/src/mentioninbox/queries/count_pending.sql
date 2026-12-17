SELECT count(bounded_pending.id)
FROM (
    SELECT id
    FROM mention_inbox_items
    WHERE state = 'pending'
    LIMIT 10_000
) AS bounded_pending
