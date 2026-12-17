SELECT d.room_id, d.user_id, d.thread_id, d.target_cursor, d.operation,
       d.expected_revision = coalesce(c.revision, 0) AS current
FROM chat_summary_deliveries AS d
LEFT JOIN chat_summary_cursors AS c
    ON c.room_id = d.room_id AND c.user_id = d.user_id AND c.thread_id = d.thread_id
WHERE d.canonical_message_id = ?1 AND d.state = 'confirmed'
