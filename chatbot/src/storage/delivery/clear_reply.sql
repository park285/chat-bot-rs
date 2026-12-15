UPDATE question_reply_outbox
SET state = 'finalized',
    reply_text = '[finalized]',
    storage_text = '',
    artifact_format = '',
    artifact_file_name = '',
    artifact_content_type = '',
    artifact_content = x'',
    model = '',
    persona = '',
    terminal_at = coalesce(terminal_at, ?2)
WHERE canonical_message_id = ?1
  AND (state = 'finalized' OR (state = 'delivered' AND (
      reply_kind = 'notice'
      OR EXISTS (SELECT 1 FROM chatbot_reconciled_usage WHERE canonical_message_id = ?1)
  )))
