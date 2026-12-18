UPDATE question_reply_outbox
SET state = 'blocked',
    artifact_format = '',
    artifact_file_name = '',
    artifact_content_type = '',
    artifact_content = x'',
    delivered_at = NULL,
    terminal_at = coalesce(terminal_at, ?2)
WHERE canonical_message_id = ?1 AND state IN ('staged', 'blocked')
