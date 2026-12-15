SELECT id, message_id, created_at FROM iris_webhook_inbox
WHERE scope = ?1 AND status = 'pending' AND created_at < ?2
  AND (created_at, id) > (?4, ?5)
ORDER BY created_at, id
LIMIT ?3
