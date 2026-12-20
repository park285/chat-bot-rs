SELECT id, message_id, created_at FROM iris_webhook_inbox
WHERE scope = ?1 AND id = ?2 AND message_id = ?3
  AND status = 'processing' AND claim_token = ?4
  AND lease_until > ?5
