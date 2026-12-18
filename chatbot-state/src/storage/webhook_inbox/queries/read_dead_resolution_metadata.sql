SELECT * FROM chatbot_webhook_inbox_metadata
WHERE inbox_id IN (SELECT value FROM json_each(?1))
ORDER BY inbox_id
