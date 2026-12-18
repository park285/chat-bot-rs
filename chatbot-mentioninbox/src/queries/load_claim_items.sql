SELECT id,
       room_id,
       target_user_id,
       source_message_id,
       source_thread_scope,
       coalesce(source_thread_id, ''),
       sender_user_id,
       sender_name_snapshot,
       mentioned_at,
       state,
       coalesce(claim_id, ''),
       resolution_reason,
       consumed_at,
       created_at,
       updated_at
FROM mention_inbox_items
WHERE claim_id = ?1
ORDER BY mentioned_at, id
