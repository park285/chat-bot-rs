WITH RECURSIVE
front AS MATERIALIZED (
    SELECT i.id, i.available_at, i.created_at,
           NOT EXISTS (
               SELECT 1 FROM iris_webhook_inbox AS previous
               WHERE previous.scope = ?1 AND previous.ordering_key = i.ordering_key
                 AND previous.status IN ('pending', 'processing') AND previous.id < i.id
           ) AS eligible
    FROM iris_webhook_inbox AS i INDEXED BY idx_iris_webhook_inbox_claim
    WHERE i.scope = ?1 AND i.status IN ('pending', 'processing')
      AND i.status = 'pending' AND i.available_at <= ?2
    ORDER BY i.available_at, i.created_at, i.id
    LIMIT ?3
),
heads(id) AS (
    SELECT (
        SELECT id FROM iris_webhook_inbox
        WHERE scope = ?1 AND status IN ('pending', 'processing')
        ORDER BY ordering_key, id LIMIT 1
    )
    WHERE EXISTS (SELECT 1 FROM front WHERE NOT eligible)
      AND (SELECT count(*) FROM front) = ?3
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
SELECT id, available_at
FROM (
    SELECT id, available_at, created_at
    FROM front WHERE eligible AND NOT EXISTS (SELECT 1 FROM heads)
    UNION ALL
    SELECT i.id, i.available_at, i.created_at
    FROM heads
    CROSS JOIN iris_webhook_inbox AS i ON i.id = heads.id
    WHERE i.available_at <= ?2 AND i.status = 'pending'
    ORDER BY available_at, created_at, id
    LIMIT ?3
)
ORDER BY available_at, created_at, id
