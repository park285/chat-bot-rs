SELECT message_id, state, state IN ('reserved', 'provider_started') AND claim_expires_at > ?2
FROM draw_operations
WHERE message_id IN (SELECT ids.value FROM json_each(?1) AS ids)
