SELECT count(id),
       coalesce((?1 - min(terminal_at)) / 1000.0, 0),
       (SELECT count(inbox.id) FROM iris_webhook_inbox AS inbox
        JOIN chatbot_webhook_inbox_metadata AS metadata ON metadata.inbox_id = inbox.id
        WHERE inbox.scope = 'chatbotrs' AND inbox.status = 'manual_review' AND metadata.resolved_at IS NULL)
FROM iris_webhook_inbox
WHERE scope = 'chatbotrs' AND status = 'manual_review'
