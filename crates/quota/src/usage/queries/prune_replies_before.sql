WITH active AS (
    SELECT reply.canonical_message_id, reply.created_at AS retention_at
    FROM question_reply_outbox AS reply
    WHERE reply.created_at < ?1
      AND reply.state IN ('staged', 'delivered')
      AND NOT EXISTS (
          SELECT 1
          FROM iris_webhook_inbox
          WHERE iris_webhook_inbox.message_id = reply.canonical_message_id
            AND iris_webhook_inbox.scope = 'chatbotrs' AND iris_webhook_inbox.status IN ('pending', 'processing')
      )
    ORDER BY reply.created_at, reply.canonical_message_id
    LIMIT ?2
), terminal AS (
    SELECT reply.canonical_message_id, reply.terminal_at AS retention_at
    FROM question_reply_outbox AS reply
    WHERE reply.terminal_at < ?1
      AND reply.state IN ('blocked', 'finalized', 'canceled')
      AND NOT EXISTS (
          SELECT 1
          FROM iris_webhook_inbox
          WHERE iris_webhook_inbox.message_id = reply.canonical_message_id
            AND iris_webhook_inbox.scope = 'chatbotrs' AND iris_webhook_inbox.status IN ('pending', 'processing')
      )
    ORDER BY reply.terminal_at, reply.canonical_message_id
    LIMIT ?2
)
DELETE FROM question_reply_outbox
WHERE canonical_message_id IN (
    SELECT candidate.canonical_message_id
    FROM (
        SELECT canonical_message_id, retention_at FROM active
        UNION ALL
        SELECT canonical_message_id, retention_at FROM terminal
    ) AS candidate
    ORDER BY candidate.retention_at, candidate.canonical_message_id
    LIMIT ?2
)
