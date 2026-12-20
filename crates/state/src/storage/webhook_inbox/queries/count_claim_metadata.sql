SELECT count(*)
FROM chatbot_webhook_inbox_metadata
WHERE inbox_id IN (SELECT ids.value FROM json_each(?1) AS ids)
