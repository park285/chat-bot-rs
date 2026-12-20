SELECT id, message_id, lease_until
FROM iris_webhook_inbox
WHERE scope = ?1 AND status = 'processing' AND lease_until < ?2
  AND (lease_until, id) > (?4, ?5)
ORDER BY lease_until, id
LIMIT ?3
