UPDATE mention_digest_claims
SET markdown_body = ?2,
    body_sha256 = ?3,
    rich_text = ?5,
    state = 'ready',
    updated_at = ?4
WHERE id = ?1
  AND state = 'preparing'
  AND markdown_body IS NULL
  AND body_sha256 IS NULL
RETURNING id,
          room_id,
          target_user_id,
          return_message_id,
          reply_thread_id,
          reply_thread_scope,
          returned_at,
          state,
          markdown_body,
          body_sha256,
          remaining_count,
          attempts,
          first_attempt_at,
          last_attempt_at,
          completed_at,
          created_at,
          updated_at,
          rich_text
