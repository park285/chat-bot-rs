DELETE FROM ai_usage_ledger
WHERE canonical_message_id IN (
    SELECT ledger.canonical_message_id
    FROM ai_usage_ledger AS ledger
    WHERE ledger.used_date < ?1
      AND NOT EXISTS (
          SELECT 1
          FROM iris_webhook_inbox
          WHERE iris_webhook_inbox.message_id = ledger.canonical_message_id
            AND iris_webhook_inbox.scope = 'chatbotrs' AND iris_webhook_inbox.status IN ('pending', 'processing')
      )
    ORDER BY ledger.used_date, ledger.canonical_message_id
    LIMIT ?2
)
