SELECT canonical_message_id, user_id, room_id, thread_id, thread_scope, client_request_id, reply_text, storage_text,
       artifact_format, artifact_file_name, artifact_content_type, artifact_content,
       input_tokens, output_tokens, total_tokens, cached_input_tokens,
       reasoning_output_tokens, model, active_session_id, session_thread_id, reply_kind, state, rich_text, persona, image_prompt
FROM question_reply_outbox
WHERE canonical_message_id = ?1
