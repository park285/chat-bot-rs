UPDATE chatbot_webhook_inbox_metadata
SET last_error = coalesce(?2, last_error), retry_scheduled = ?3
WHERE inbox_id IN (SELECT ids.value FROM json_each(?1) AS ids)
