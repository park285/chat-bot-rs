UPDATE question_reply_outbox
SET state = 'blocked', terminal_at = coalesce(terminal_at, ?2)
WHERE canonical_message_id IN (SELECT message_id FROM iris_webhook_inbox WHERE id IN (SELECT value FROM json_each(?1)))
    AND state = 'staged'
