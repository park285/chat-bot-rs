UPDATE ai_usage_ledger
SET state = 'delivered'
WHERE canonical_message_id = ?1
  AND EXISTS (
      SELECT 1 FROM chatbot_reply_usage AS q
      WHERE q.canonical_message_id = ?1 AND q.user_id = ai_usage_ledger.user_id
        AND q.billable = ai_usage_ledger.token_count
  )
