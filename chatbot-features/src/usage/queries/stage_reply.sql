WITH session_state AS (
    SELECT EXISTS (
        SELECT 1
        FROM session_deletion_tombstones
        WHERE session_id = ?19 AND state = 'deleted' AND ?19 <> ''
    ) AS deleted
)
INSERT INTO question_reply_outbox (
    canonical_message_id, user_id, room_id, thread_id, thread_scope, client_request_id, reply_text, storage_text,
    artifact_format, artifact_file_name, artifact_content_type, artifact_content,
    input_tokens, output_tokens, total_tokens, cached_input_tokens,
    reasoning_output_tokens, model, active_session_id, session_thread_id, reply_kind,
    state, created_at, terminal_at, rich_text, persona, image_prompt
)
SELECT ?1, ?2, ?3,
       iif(deleted, '', ?4),
       iif(deleted, 0, ?5),
       ?6,
       iif(deleted, '[canceled]', ?7),
       iif(deleted, '', ?8),
       iif(deleted, '', ?9),
       iif(deleted, '', ?10),
       iif(deleted, '', ?11),
       iif(deleted, x'', ?12),
       iif(deleted, 0, ?13),
       iif(deleted, 0, ?14),
       iif(deleted, 0, ?15),
       iif(deleted, 0, ?16),
       iif(deleted, 0, ?17),
       iif(deleted, '', ?18),
       ?19,
       iif(deleted, '', ?20),
       ?21,
       iif(deleted, 'canceled', 'staged'),
       ?23,
       iif(deleted, ?23, NULL),
       ?22,
       iif(deleted, '', ?24),
       ?25
FROM session_state
WHERE true
ON CONFLICT (canonical_message_id) DO NOTHING
