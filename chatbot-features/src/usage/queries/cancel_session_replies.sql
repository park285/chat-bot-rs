UPDATE question_reply_outbox
SET state = 'canceled',
    thread_id = '',
    thread_scope = 0,
    reply_text = '[canceled]',
    storage_text = '',
    artifact_format = '',
    artifact_file_name = '',
    artifact_content_type = '',
    artifact_content = x'',
    input_tokens = 0,
    output_tokens = 0,
    total_tokens = 0,
    cached_input_tokens = 0,
    reasoning_output_tokens = 0,
    model = '',
    persona = '',
    session_thread_id = '',
    delivered_at = NULL,
    terminal_at = coalesce(terminal_at, ?2)
WHERE active_session_id = ?1
  AND active_session_id <> ''
  AND state IN ('staged', 'delivered', 'blocked', 'canceled')
