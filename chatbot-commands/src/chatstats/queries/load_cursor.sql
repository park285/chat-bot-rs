SELECT last_message_id, revision
FROM chat_summary_cursors
WHERE room_id = ?1 AND user_id = ?2 AND thread_id = ?3
