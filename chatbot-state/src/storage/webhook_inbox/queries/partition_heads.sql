WITH RECURSIVE heads(id) AS (
    SELECT (
        SELECT id FROM iris_webhook_inbox
        WHERE scope = ?1 AND status IN ('pending', 'processing')
        ORDER BY ordering_key, id LIMIT 1
    )
    UNION ALL
    SELECT (
        SELECT id FROM iris_webhook_inbox
        WHERE scope = ?1 AND status IN ('pending', 'processing')
          AND ordering_key > current_head.ordering_key
        ORDER BY ordering_key, id LIMIT 1
    )
    FROM heads
    CROSS JOIN iris_webhook_inbox AS current_head ON current_head.id = heads.id
)
SELECT i.available_at, i.created_at, i.id, i.status = 'pending' AND i.available_at <= ?2
FROM heads
CROSS JOIN iris_webhook_inbox AS i ON i.id = heads.id
