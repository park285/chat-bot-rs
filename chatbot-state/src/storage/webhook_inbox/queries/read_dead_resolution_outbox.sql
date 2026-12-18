SELECT * FROM question_reply_outbox
WHERE canonical_message_id IN (SELECT message_id FROM iris_webhook_inbox WHERE id IN (SELECT value FROM json_each(?1)))
ORDER BY canonical_message_id
