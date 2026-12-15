SELECT i.id, i.available_at,
       NOT EXISTS (
           SELECT 1 FROM iris_webhook_inbox AS previous
           WHERE previous.scope = ?1 AND previous.ordering_key = i.ordering_key
             AND previous.status IN ('pending', 'processing') AND previous.id < i.id
       )
FROM iris_webhook_inbox AS i INDEXED BY idx_iris_webhook_inbox_claim
WHERE i.scope = ?1 AND i.status IN ('pending', 'processing')
  AND i.status = 'pending' AND i.available_at <= ?2
ORDER BY i.available_at, i.created_at, i.id
