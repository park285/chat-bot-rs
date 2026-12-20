SELECT coalesce((?1 - min(created_at)) / 1000.0, 0)
FROM iris_webhook_inbox
WHERE scope = 'chatbotrs'
  AND status = 'pending'
  AND id IN (SELECT inbox_id FROM chatbot_webhook_inbox_metadata WHERE retry_scheduled)
