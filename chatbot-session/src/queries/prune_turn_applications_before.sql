DELETE FROM session_turn_applications
WHERE canonical_message_id IN (
    SELECT application.canonical_message_id
    FROM session_turn_applications AS application
    WHERE application.applied_at < ?1
      AND NOT EXISTS (
          SELECT 1
          FROM iris_webhook_inbox
          WHERE iris_webhook_inbox.message_id = application.canonical_message_id
            AND iris_webhook_inbox.scope = 'chatbotrs' AND iris_webhook_inbox.status IN ('pending', 'processing')
      )
      AND NOT EXISTS (
          SELECT 1
          FROM question_reply_outbox
          WHERE question_reply_outbox.canonical_message_id = application.canonical_message_id
            AND question_reply_outbox.state IN ('staged', 'delivered')
      )
    ORDER BY application.applied_at, application.canonical_message_id
    LIMIT ?2
)
