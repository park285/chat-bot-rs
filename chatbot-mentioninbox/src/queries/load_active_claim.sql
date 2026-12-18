SELECT id,
       room_id,
       target_user_id,
       return_message_id,
       reply_thread_id,
       reply_thread_scope,
       returned_at,
       state,
       coalesce(markdown_body, ''),
       coalesce(body_sha256, ''),
       remaining_count,
       attempts,
       first_attempt_at,
       last_attempt_at,
       completed_at,
       created_at,
       updated_at,
       rich_text
FROM mention_digest_claims
WHERE room_id = ?1
  AND target_user_id = ?2
  AND state IN ('preparing', 'ready')
ORDER BY created_at, id
LIMIT 1
