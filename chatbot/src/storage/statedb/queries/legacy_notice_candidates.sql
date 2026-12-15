SELECT i.id, i.message_id, q.client_request_id
FROM iris_webhook_inbox AS i
CROSS JOIN question_reply_outbox AS q ON q.canonical_message_id = i.message_id
LEFT JOIN chatbot_webhook_inbox_metadata AS m ON m.inbox_id = i.id
WHERE i.scope = 'chatbotrs' AND i.status IN ('pending', 'processing')
  AND q.reply_kind = 'notice' AND q.state IN ('delivered', 'finalized')
  AND m.command_effect IS NULL
