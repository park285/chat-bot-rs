UPDATE question_reply_outbox
SET state = 'delivered', delivered_at = coalesce(delivered_at, ?2)
WHERE canonical_message_id = ?1 AND state IN ('staged', 'delivered')
RETURNING total_tokens, input_tokens, output_tokens
