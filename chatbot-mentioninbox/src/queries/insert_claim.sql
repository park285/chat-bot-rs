INSERT INTO mention_digest_claims (
    id,
    room_id,
    target_user_id,
    return_message_id,
    reply_thread_id,
    reply_thread_scope,
    returned_at,
    state,
    remaining_count,
    created_at,
    updated_at
)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'preparing', ?8, ?9, ?9)
ON CONFLICT (id) DO NOTHING
