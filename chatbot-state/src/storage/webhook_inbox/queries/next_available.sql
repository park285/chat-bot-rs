SELECT available_at
FROM iris_webhook_inbox
WHERE scope = ?1 AND status IN ('pending', 'processing') AND available_at > ?2
ORDER BY available_at
LIMIT 1
